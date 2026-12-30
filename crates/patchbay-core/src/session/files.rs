//! Browsing a server's files and copying them both ways, over SFTP.
//!
//! Rules this module keeps:
//! - a file is written under a temporary name and moved into place only when it is complete;
//! - nothing is replaced without being asked to;
//! - names from the server never decide where on this computer something is written;
//! - links to folders are not followed, so a copy or a delete stays inside the folder it was given.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::{StreamExt, TryStreamExt, stream};
use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileAttributes, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
use super::shell::End;
use super::{Event, Sink};
use crate::error::{AppError, Code, Result};
use crate::model::new_id;
use crate::validate::{is_device, printable};

const PART: &str = ".patchbay-part";
const CHUNK: usize = 256 * 1024;
/// Files copied at the same time within one transfer.
const SIDE_BY_SIDE: usize = 4;
const MAX_ENTRIES: usize = 20_000;
const MAX_EDIT: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Folder,
    File,
    /// A socket, device or link that leads nowhere.
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub link: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
    /// As `ls` shows it, for example `rwxr-xr-x`.
    pub mode: String,
    /// The name is not valid text, so it cannot be used from here.
    pub odd: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    /// There were too many to show.
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Counting,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub upload: bool,
    pub state: State,
    pub files: usize,
    pub done: u64,
    pub total: u64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    #[default]
    Ask,
    Replace,
    KeepBoth,
}

pub struct Files {
    sftp: SftpSession,
    home: String,
    sink: Arc<dyn Sink>,
    stop: CancellationToken,
    running: Mutex<HashMap<String, CancellationToken>>,
    /// Where finished downloads went, so they can be shown to the user.
    places: Mutex<HashMap<String, PathBuf>>,
    /// Unfinished uploads to clear away.
    litter: Mutex<Vec<String>>,
}

// ---- names and paths -------------------------------------------------------------------------

/// Checks a path that came from the UI.
fn remote_path(p: &str) -> Result<&str> {
    if !p.starts_with('/') || p.contains('\0') || p.len() > 4096 {
        return Err(AppError::invalid("That is not a full path on the server."));
    }
    Ok(p)
}

fn remote_name(n: &str) -> Result<&str> {
    if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\0']) || n.len() > 255 {
        return Err(AppError::invalid("That name cannot be used for a file or folder."));
    }
    Ok(n)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

fn base(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

/// A server's file name made safe to use on this computer.
pub fn local_name(remote: &str) -> String {
    let s: String = remote.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':') || cfg!(windows) && r#"<>"|?*"#.contains(c) { '_' } else { c }).collect();
    // Windows drops dots and spaces from the end, so what is written would not be found again.
    let mut s = s.trim_end_matches(|c: char| c.is_whitespace() || cfg!(windows) && c == '.').to_string();
    if cfg!(windows) && is_device(&s) {
        s.insert(0, '_');
    }
    while s.len() > 200 {
        s.pop();
    }
    if s.is_empty() || s == "." || s == ".." { "file".into() } else { s }
}

/// `report.pdf`, then `report (2).pdf`.
fn numbered(name: &str, n: usize) -> String {
    match name.rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && ext.len() <= 8) {
        _ if n == 1 => name.to_string(),
        Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
        None => format!("{name} ({n})"),
    }
}

fn free_local(dir: &Path, name: &str) -> PathBuf {
    (1..).map(|n| dir.join(numbered(name, n))).find(|p| p.symlink_metadata().is_err()).expect("numbers do not run out")
}

fn mode_text(mode: u32) -> String {
    (0..9).rev().map(|b| if mode >> b & 1 == 1 { ['x', 'w', 'r'][b % 3] } else { '-' }).collect()
}

// ---- errors ----------------------------------------------------------------------------------

fn oops(doing: &str, e: &SftpError) -> AppError {
    let code = match e {
        SftpError::Timeout => Code::Timeout,
        SftpError::UnexpectedBehavior(_) => Code::ConnectionLost,
        _ => Code::Io,
    };
    let why = match e {
        SftpError::Status(s) => match s.status_code {
            StatusCode::PermissionDenied => "the server did not give permission".to_string(),
            StatusCode::NoSuchFile => "it is not there any more".into(),
            StatusCode::OpUnsupported => "the server does not support it".into(),
            _ => {
                let said = printable(&s.error_message, 200).trim().to_string();
                if said.is_empty() || said == "Failure" { "the server refused".into() } else { format!("the server said \u{201c}{said}\u{201d}") }
            }
        },
        SftpError::Timeout => "the server took too long to answer".into(),
        SftpError::UnexpectedBehavior(_) => "the connection was lost".into(),
        _ => "the server\u{2019}s answer was not understood".into(),
    };
    AppError::new(code, format!("Could not {doing}: {why}."))
}

fn oops_io(doing: &str, e: &std::io::Error) -> AppError {
    match e.get_ref().and_then(|x| x.downcast_ref::<SftpError>()) {
        Some(s) => oops(doing, s),
        None if e.kind() == std::io::ErrorKind::StorageFull => AppError::new(Code::Io, format!("Could not {doing}: this computer\u{2019}s disk is full.")),
        None => AppError::io(doing, e),
    }
}

// ---- progress --------------------------------------------------------------------------------

struct Progress {
    now: Mutex<(Transfer, Instant)>,
    sink: Arc<dyn Sink>,
}

impl Progress {
    fn change(&self, urgent: bool, f: impl FnOnce(&mut Transfer)) {
        let mut g = self.now.lock().unwrap();
        f(&mut g.0);
        if urgent || g.1.elapsed() > Duration::from_millis(100) {
            g.1 = Instant::now();
            self.sink.event(Event::Transfer { transfer: g.0.clone() });
        }
    }

    fn moved(&self, n: usize) {
        self.change(false, |t| t.done += n as u64);
    }
}

/// One file to copy.
struct Job {
    from: String,
    to: String,
    size: u64,
    mode: Option<u32>,
    modified: Option<u32>,
}

#[derive(Default)]
struct Plan {
    jobs: Vec<Job>,
    skipped: usize,
    /// Private keys found among the files. They stay on this computer.
    keys: usize,
}

// ---- the session -----------------------------------------------------------------------------

/// Opens SFTP on the channel and serves until it is closed.
pub async fn run(
    conn: &Arc<Connection>,
    mut channel: Channel<Msg>,
    place: &Mutex<Option<Arc<Files>>>,
    stop: &CancellationToken,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    let refused = || {
        AppError::new(Code::ChannelRefused, "Signed in, but this server does not offer file transfer.")
            .hint("It needs the sftp subsystem, which most SSH servers have switched on.")
    };
    channel.request_subsystem(true, "sftp").await.map_err(|_| refused())?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => return Err(refused()),
            Some(_) => {}
        }
    }
    // Slow links need time for what is already queued. A dead one is noticed by the keepalive.
    let config = Config { request_timeout_secs: 180, ..Config::default() };
    let sftp = SftpSession::new_with_config(channel.into_stream(), config).await.map_err(|_| refused())?;
    let home = sftp.canonicalize(".").await.map_err(|e| oops("find your home folder", &e))?;
    let files = Arc::new(Files {
        sftp,
        home,
        sink: sink.clone(),
        stop: stop.child_token(),
        running: Mutex::default(),
        places: Mutex::default(),
        litter: Mutex::default(),
    });
    *place.lock().unwrap() = Some(files.clone());
    ready();
    let end = tokio::select! {
        why = conn.ended() => End::Lost(why),
        () = stop.cancelled() => End::ByUser,
    };
    *place.lock().unwrap() = None;
    files.stop.cancel();
    // Give copies a moment to clear away what they had not finished.
    for _ in 0..40 {
        if matches!(end, End::Lost(_)) || files.running.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Ok(end)
}

impl Files {
    pub async fn list(&self, path: Option<&str>) -> Result<Listing> {
        let path = match path {
            None => self.home.clone(),
            Some(p) => self.sftp.canonicalize(remote_path(p)?).await.map_err(|e| oops("open that folder", &e))?,
        };
        let found = self.sftp.read_dir(path.as_str()).await.map_err(|e| oops(&format!("open {}", base(&path)), &e))?;
        let mut all: Vec<_> = found.collect();
        let cut = all.len() > MAX_ENTRIES;
        all.truncate(MAX_ENTRIES);
        let entries = stream::iter(all)
            .map(|e| async move {
                let (name, mut meta) = (e.file_name(), e.metadata());
                let link = meta.is_symlink();
                if link {
                    // Show what the link leads to.
                    meta = self.sftp.metadata(e.path()).await.unwrap_or_default();
                }
                let kind = if meta.is_dir() { Kind::Folder } else if meta.is_regular() { Kind::File } else { Kind::Other };
                Entry {
                    odd: name.contains('\u{fffd}') || remote_name(&name).is_err(),
                    name,
                    kind,
                    link,
                    size: meta.len(),
                    modified: meta.mtime,
                    mode: meta.permissions.map(mode_text).unwrap_or_default(),
                }
            })
            .buffered(32)
            .collect()
            .await;
        Ok(Listing { path, entries, cut })
    }

    async fn kind_of(&self, path: &str) -> Result<Option<FileAttributes>> {
        match self.sftp.symlink_metadata(path).await {
            Ok(m) => Ok(Some(m)),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
            Err(e) => Err(oops(&format!("look at {}", base(path)), &e)),
        }
    }

    fn taken(name: &str) -> AppError {
        AppError::new(Code::Conflict, format!("There is already something called \u{201c}{name}\u{201d} here."))
    }

    pub async fn make_folder(&self, dir: &str, name: &str) -> Result<()> {
        let path = join(remote_path(dir)?, remote_name(name.trim())?);
        if self.kind_of(&path).await?.is_some() {
            return Err(Self::taken(name.trim()));
        }
        self.sftp.create_dir(path).await.map_err(|e| oops("make the folder", &e))
    }

    pub async fn rename(&self, dir: &str, from: &str, to: &str) -> Result<()> {
        let dir = remote_path(dir)?;
        let (a, b) = (join(dir, remote_name(from)?), join(dir, remote_name(to.trim())?));
        if a == b {
            return Ok(());
        }
        if self.kind_of(&b).await?.is_some() {
            return Err(Self::taken(to.trim()));
        }
        self.sftp.rename(a, b).await.map_err(|e| oops(&format!("rename {from}"), &e))
    }

    /// Deletes files and whole folders. A link is deleted, not what it leads to.
    pub async fn delete(&self, paths: &[String]) -> Result<usize> {
        let mut gone = 0;
        for p in paths {
            remote_name(base(remote_path(p)?))?;
            let Some(meta) = self.kind_of(p).await? else { continue };
            // Folders are listed before what is in them, so they are removed in reverse.
            let (mut open, mut folders) = (vec![], vec![]);
            if meta.is_dir() {
                open.push(p.clone());
            } else {
                self.sftp.remove_file(p.as_str()).await.map_err(|e| oops(&format!("delete {}", base(p)), &e))?;
                gone += 1;
            }
            while let Some(dir) = open.pop() {
                let inside = self.sftp.read_dir(dir.as_str()).await.map_err(|e| oops(&format!("open {}", base(&dir)), &e))?;
                let mut leaves = vec![];
                for e in inside {
                    if e.metadata().is_dir() { open.push(e.path()) } else { leaves.push(e.path()) }
                }
                gone += leaves.len();
                stream::iter(leaves)
                    .map(|f| async move {
                        if self.stop.is_cancelled() {
                            return Err(AppError::cancelled());
                        }
                        self.sftp.remove_file(f.as_str()).await.map_err(|e| oops(&format!("delete {}", base(&f)), &e))
                    })
                    .buffer_unordered(16)
                    .try_collect::<Vec<()>>()
                    .await?;
                folders.push(dir);
            }
            for dir in folders.iter().rev() {
                self.sftp.remove_dir(dir.as_str()).await.map_err(|e| oops(&format!("delete {}", base(dir)), &e))?;
                gone += 1;
            }
        }
        Ok(gone)
    }

    pub fn cancel(&self, id: &str) {
        if let Some(t) = self.running.lock().unwrap().get(id) {
            t.cancel();
        }
    }

    pub fn place(&self, id: &str) -> Option<PathBuf> {
        self.places.lock().unwrap().get(id).cloned()
    }

    /// Runs a copy in the background and reports on it. Returns its id.
    fn start<F, Fut>(self: &Arc<Self>, name: String, upload: bool, work: F) -> String
    where
        F: FnOnce(Arc<Self>, Arc<Progress>, String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<String>>> + Send,
    {
        let id = new_id();
        let transfer = Transfer { id: id.clone(), name, upload, state: State::Counting, files: 0, done: 0, total: 0, note: None };
        let progress = Arc::new(Progress { now: Mutex::new((transfer, Instant::now())), sink: self.sink.clone() });
        progress.change(true, |_| {});
        let stop = self.stop.child_token();
        self.running.lock().unwrap().insert(id.clone(), stop.clone());
        let (me, key) = (self.clone(), id.clone());
        tokio::spawn(async move {
            let done = tokio::select! {
                r = work(me.clone(), progress.clone(), key.clone()) => r,
                () = stop.cancelled() => Err(AppError::cancelled()),
            };
            let litter = std::mem::take(&mut *me.litter.lock().unwrap());
            for p in litter {
                let _ = tokio::time::timeout(Duration::from_secs(3), me.sftp.remove_file(p)).await;
            }
            progress.change(true, |t| match done {
                Ok(note) => (t.state, t.note, t.done) = (State::Done, note, t.total),
                Err(e) if e.code == Code::Cancelled => t.state = State::Cancelled,
                Err(e) => (t.state, t.note) = (State::Failed, Some(e.message)),
            });
            me.running.lock().unwrap().remove(&key);
        });
        id
    }

    // ---- from the server ---------------------------------------------------------------------

    pub fn download(self: &Arc<Self>, paths: Vec<String>, into: PathBuf) -> Result<String> {
        for p in &paths {
            remote_name(base(remote_path(p)?))?;
        }
        let first = paths.first().ok_or_else(|| AppError::invalid("Choose something to download."))?;
        Ok(self.start(batch_name(base(first), paths.len()), false, move |me, progress, id| async move {
            tokio::fs::create_dir_all(&into).await.map_err(|e| AppError::io("use that folder", &e))?;
            let mut plan = Plan::default();
            let mut first_place = None;
            for p in &paths {
                let meta = me.sftp.metadata(p.as_str()).await.map_err(|e| oops(&format!("read {}", base(p)), &e))?;
                let to = free_local(&into, &local_name(base(p)));
                first_place.get_or_insert_with(|| to.clone());
                if meta.is_dir() {
                    me.plan_download(p, &to, &mut plan).await?;
                } else if meta.is_regular() {
                    plan.jobs.push(Job { from: p.clone(), to: to.display().to_string(), size: meta.len(), mode: meta.permissions, modified: meta.mtime });
                } else {
                    plan.skipped += 1;
                }
            }
            me.copy_all(plan, &progress, |job| me.fetch(job, &progress)).await.inspect(|_| {
                if let Some(p) = first_place {
                    me.places.lock().unwrap().insert(id, p);
                }
            })
        }))
    }

    /// Makes the folders on this side and lists the files that go in them.
    async fn plan_download(&self, from: &str, to: &Path, plan: &mut Plan) -> Result<()> {
        let mut open = vec![(from.to_string(), to.to_path_buf())];
        while let Some((from, to)) = open.pop() {
            tokio::fs::create_dir(&to).await.map_err(|e| AppError::io("make a folder", &e))?;
            let inside = self.sftp.read_dir(from.as_str()).await.map_err(|e| oops(&format!("open {}", base(&from)), &e))?;
            for e in inside {
                let (name, mut meta) = (e.file_name(), e.metadata());
                if meta.is_symlink() {
                    meta = self.sftp.metadata(e.path()).await.unwrap_or_default();
                    if meta.is_dir() {
                        meta = FileAttributes::default();
                    }
                }
                let to = free_local(&to, &local_name(&name));
                if name.contains('\u{fffd}') {
                    plan.skipped += 1;
                } else if meta.is_dir() {
                    open.push((e.path(), to));
                } else if meta.is_regular() {
                    plan.jobs.push(Job { from: e.path(), to: to.display().to_string(), size: meta.len(), mode: meta.permissions, modified: meta.mtime });
                } else {
                    plan.skipped += 1;
                }
            }
        }
        Ok(())
    }

    async fn copy_all<'a, Fut>(&self, plan: Plan, progress: &Progress, copy: impl Fn(Job) -> Fut) -> Result<Option<String>>
    where
        Fut: Future<Output = Result<()>> + 'a,
    {
        let (files, total) = (plan.jobs.len(), plan.jobs.iter().map(|j| j.size).sum());
        progress.change(true, |t| (t.state, t.files, t.total) = (State::Running, files, total));
        let results: Vec<Result<()>> = stream::iter(plan.jobs).map(copy).buffer_unordered(SIDE_BY_SIDE).collect().await;
        let mut bad: Vec<AppError> = results.into_iter().filter_map(Result::err).collect();
        let mut left = vec![];
        match plan.skipped {
            0 => {}
            1 => left.push("1 link or special file was left out.".to_string()),
            n => left.push(format!("{n} links or special files were left out.")),
        }
        match plan.keys {
            0 => {}
            1 => left.push("1 private key was left out, because keys stay on this computer.".to_string()),
            n => left.push(format!("{n} private keys were left out, because keys stay on this computer.")),
        }
        match bad.len() {
            0 => Ok((!left.is_empty()).then(|| left.join(" "))),
            1 => Err(bad.remove(0)),
            n => Err(AppError { message: format!("{n} of {files} files were not copied. The first: {}", bad[0].message), ..bad.remove(0) }),
        }
    }

    async fn fetch(&self, job: Job, progress: &Progress) -> Result<()> {
        let to = PathBuf::from(&job.to);
        let part = Part::local(&to);
        let doing = format!("download {}", base(&job.from));
        let mut from = self.sftp.open(job.from.as_str()).await.map_err(|e| oops(&doing, &e))?;
        let mut out = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part.0).await.map_err(|e| oops_io(&doing, &e))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = from.read(&mut buf).await.map_err(|e| oops_io(&doing, &e))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await.map_err(|e| oops_io(&doing, &e))?;
            progress.moved(n);
        }
        out.flush().await.map_err(|e| oops_io(&doing, &e))?;
        let out = out.into_std().await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Runnable files stay runnable. Nothing becomes writable by others.
            let _ = out.set_permissions(std::fs::Permissions::from_mode(0o644 | job.mode.unwrap_or(0) & 0o111));
        }
        if let Some(t) = job.modified {
            let _ = out.set_modified(UNIX_EPOCH + Duration::from_secs(t.into()));
        }
        drop(out);
        let to = if to.symlink_metadata().is_ok() {
            free_local(to.parent().unwrap_or(Path::new("/")), &to.file_name().unwrap_or_default().to_string_lossy())
        } else {
            to
        };
        std::fs::rename(&part.0, to).map_err(|e| oops_io(&doing, &e))
    }

    // ---- to the server -----------------------------------------------------------------------

    /// Names that are already in the folder.
    pub async fn conflicts(&self, paths: &[PathBuf], dir: &str) -> Result<Vec<String>> {
        let dir = remote_path(dir)?;
        let mut out = vec![];
        for p in paths {
            let name = file_name(p)?;
            if self.kind_of(&join(dir, &name)).await?.is_some() {
                out.push(name);
            }
        }
        Ok(out)
    }

    pub fn upload(self: &Arc<Self>, paths: Vec<PathBuf>, dir: String, how: OnConflict) -> Result<String> {
        remote_path(&dir)?;
        let first = file_name(paths.first().ok_or_else(|| AppError::invalid("Choose something to upload."))?)?;
        Ok(self.start(batch_name(&first, paths.len()), true, move |me, progress, _| async move {
            let mut plan = Plan::default();
            for p in &paths {
                let mut name = file_name(p)?;
                let there = me.kind_of(&join(&dir, &name)).await?;
                if there.is_some() {
                    match how {
                        OnConflict::Ask => return Err(Self::taken(&name)),
                        OnConflict::Replace => {}
                        OnConflict::KeepBoth => {
                            let mut n = 2;
                            while me.kind_of(&join(&dir, &numbered(&name, n))).await?.is_some() {
                                n += 1;
                            }
                            name = numbered(&name, n);
                        }
                    }
                }
                me.plan_upload(p, join(&dir, &name), &mut plan).await?;
            }
            me.copy_all(plan, &progress, |job| me.send(job, &progress)).await
        }))
    }

    async fn plan_upload(&self, from: &Path, to: String, plan: &mut Plan) -> Result<()> {
        let mut open = vec![(from.to_path_buf(), to, true)];
        while let Some((from, to, top)) = open.pop() {
            let doing = format!("read {}", from.file_name().unwrap_or_default().to_string_lossy());
            let is_link = from.symlink_metadata().map_err(|e| AppError::io(&doing, &e))?.is_symlink();
            let Ok(meta) = std::fs::metadata(&from) else {
                plan.skipped += 1;
                continue;
            };
            if meta.is_dir() && (top || !is_link) {
                match self.sftp.metadata(to.as_str()).await {
                    Ok(m) if m.is_dir() => {}
                    Ok(_) => return Err(AppError::new(Code::Conflict, format!("\u{201c}{}\u{201d} is a file on the server and a folder here.", base(&to)))),
                    Err(_) => self.sftp.create_dir(to.as_str()).await.map_err(|e| oops("make a folder", &e))?,
                }
                for e in std::fs::read_dir(&from).map_err(|e| AppError::io(&doing, &e))?.flatten() {
                    match e.file_name().to_str() {
                        Some(".DS_Store") => {}
                        Some(n) => open.push((e.path(), join(&to, n), false)),
                        None => plan.skipped += 1,
                    }
                }
            } else if meta.is_file() {
                // Reads small text files only, so this costs little even for a large folder.
                if matches!(crate::keys::inspect_private(&from), Ok(Some(_))) {
                    if top {
                        return Err(AppError::new(Code::NotAllowed, format!("\u{201c}{}\u{201d} is a private key. Patchbay never sends private keys anywhere.", base(&to))));
                    }
                    plan.keys += 1;
                    continue;
                }
                #[cfg(unix)]
                let mode = Some(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777);
                #[cfg(not(unix))]
                let mode = None;
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32);
                plan.jobs.push(Job { from: from.display().to_string(), to, size: meta.len(), mode, modified });
            } else {
                plan.skipped += 1;
            }
        }
        Ok(())
    }

    async fn send(&self, job: Job, progress: &Progress) -> Result<()> {
        let name = base(&job.to).to_string();
        let doing = format!("upload {name}");
        let mut to = job.to.clone();
        let mut mode = job.mode;
        let old = self.kind_of(&to).await?;
        if let Some(m) = &old {
            if m.is_symlink() {
                // Replace what the link leads to, and keep the link.
                to = self.sftp.canonicalize(to.as_str()).await.map_err(|e| oops(&doing, &e))?;
            }
            let there = self.sftp.metadata(to.as_str()).await.unwrap_or_default();
            if there.is_dir() {
                return Err(AppError::new(Code::Conflict, format!("\u{201c}{name}\u{201d} is a folder on the server and a file here.")));
            }
            mode = there.permissions.map(|p| p & 0o7777).or(mode);
        }
        let dir = to.rsplit_once('/').map_or("", |(d, _)| d);
        // Short, so a long name does not go over the server's limit.
        let part = format!("{dir}/.{}{PART}", &new_id()[..8]);
        let mut guard = RemotePart { files: self, path: Some(part.clone()) };
        async {
            let mut from = tokio::fs::File::open(&job.from).await.map_err(|e| oops_io(&doing, &e))?;
            let mut out = self.sftp.create(part.as_str()).await.map_err(|e| oops(&doing, &e))?;
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = from.read(&mut buf).await.map_err(|e| oops_io(&doing, &e))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await.map_err(|e| oops_io(&doing, &e))?;
                progress.moved(n);
            }
            out.close().await.map_err(|e| oops_io(&doing, &e))?;
            let meta = FileAttributes { permissions: mode, atime: job.modified, mtime: job.modified, ..FileAttributes::empty() };
            let _ = self.sftp.set_metadata(part.as_str(), meta).await;
            if !self.sftp.posix_rename(part.as_str(), to.as_str()).await.map_err(|e| oops(&doing, &e))? {
                // Servers without the OpenSSH extension will not rename over a file.
                if old.is_some() {
                    self.sftp.remove_file(to.as_str()).await.map_err(|e| oops(&doing, &e))?;
                }
                self.sftp.rename(part.as_str(), to.as_str()).await.map_err(|e| oops(&doing, &e))?;
            }
            Ok(())
        }
        .await
        .inspect(|()| guard.path = None)
    }

    // ---- editing -----------------------------------------------------------------------------

    /// Fetches a text file for an editor on this computer and sends it back each time it is saved.
    pub async fn edit(self: &Arc<Self>, path: &str, dir: &Path) -> Result<PathBuf> {
        let name = remote_name(base(remote_path(path)?))?.to_string();
        let doing = format!("open {name}");
        let meta = self.sftp.metadata(path).await.map_err(|e| oops(&doing, &e))?;
        if !meta.is_regular() {
            return Err(AppError::invalid("Only ordinary files can be edited."));
        }
        if meta.len() > MAX_EDIT {
            return Err(AppError::invalid("That file is too large to edit this way.").hint("Download it instead."));
        }
        let bytes = self.sftp.read(path).await.map_err(|e| oops(&doing, &e))?;
        if bytes.contains(&0) {
            return Err(AppError::invalid(format!("\u{201c}{name}\u{201d} is not a text file.")).hint("Download it instead."));
        }
        let dir = dir.join(new_id());
        crate::files::create_private_dir(&dir).map_err(|e| AppError::io(&doing, &e))?;
        let local = dir.join(local_name(&name));
        crate::files::write_new(&local, &bytes, 0o600).map_err(|e| AppError::io(&doing, &e))?;
        tokio::spawn(self.clone().watch(path.to_string(), local.clone(), meta.mtime));
        Ok(local)
    }

    async fn watch(self: Arc<Self>, remote: String, local: PathBuf, mut theirs: Option<u32>) {
        let stamp = || -> Option<(SystemTime, u64)> { std::fs::metadata(&local).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) };
        let mut last = stamp();
        loop {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(700)) => {}
                () = self.stop.cancelled() => break,
            }
            let now = stamp();
            // Editors may write in steps or swap the file, so wait until it holds still.
            if now.is_none() || now == last {
                continue;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            if stamp() != now {
                continue;
            }
            last = now;
            let since = self.sftp.metadata(remote.as_str()).await.ok().and_then(|m| m.mtime);
            let changed = since != theirs;
            let (from, to, name) = (local.clone(), remote.clone(), base(&remote).to_string());
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.start(name.clone(), true, move |me, progress, _| async move {
                if changed {
                    return Err(AppError::new(Code::Conflict, format!("\u{201c}{name}\u{201d} changed on the server after you opened it, so your version was not saved over it.")));
                }
                let mut plan = Plan::default();
                me.plan_upload(&from, to.clone(), &mut plan).await?;
                // The time on the server is what tells a later change apart.
                plan.jobs.iter_mut().for_each(|j| j.modified = None);
                let r = me.copy_all(plan, &progress, |job| me.send(job, &progress)).await;
                let _ = tx.send(me.sftp.metadata(to.as_str()).await.ok().and_then(|m| m.mtime));
                r.map(|_| Some("Saved to the server.".into()))
            });
            if let Ok(t) = rx.await {
                theirs = t;
            }
        }
        // The copy stays: the editor may still be open, with changes that never got out.
    }
}

/// Clears away copies made for editing more than a week ago.
pub fn tidy_edits(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let ours = e.file_name().to_str().is_some_and(|n| uuid::Uuid::parse_str(n).is_ok());
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(7 * 86_400));
        if ours && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn file_name(p: &Path) -> Result<String> {
    p.file_name().and_then(|n| n.to_str()).map(str::to_owned).ok_or_else(|| AppError::invalid("One of those names cannot be sent to a server."))
}

fn batch_name(first: &str, n: usize) -> String {
    if n < 2 { first.to_string() } else { format!("{first} and {} more", n - 1) }
}

/// An unfinished download. Deleted unless it was moved into place.
struct Part(PathBuf);

impl Part {
    fn local(to: &Path) -> Self {
        Part(to.with_file_name(format!(".{}{PART}", &new_id()[..8])))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An unfinished upload. Marked for clearing away unless it was moved into place, even when the
/// copy is cancelled and simply dropped.
struct RemotePart<'a> {
    files: &'a Files,
    path: Option<String>,
}

impl Drop for RemotePart<'_> {
    fn drop(&mut self) {
        self.files.litter.lock().unwrap().extend(self.path.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_server_stay_in_their_folder() {
        for (from, to) in [("a.txt", "a.txt"), ("../../etc/passwd", ".._.._etc_passwd"), ("..", "file"), (".", "file"), ("", "file"), ("a\nb\u{1b}[2J", "a_b_[2J"), ("a:b\\c", "a_b_c"), (".bashrc", ".bashrc")] {
            assert_eq!(local_name(from), to);
            assert_eq!(Path::new("/x").join(local_name(from)).parent(), Some(Path::new("/x")));
        }
        assert!(local_name(&"é".repeat(300)).len() <= 200);
        for (from, to) in [("a?.txt", "a_.txt"), ("ends.. ", "ends"), ("NUL.txt", "_NUL.txt"), ("com1", "_com1"), ("..", "file"), ("console", "console")] {
            assert_eq!(local_name(from) == to, cfg!(windows) || from == to || from == "..", "{from}");
        }
        for bad in ["", ".", "..", "a/b", "a\0"] {
            assert!(remote_name(bad).is_err());
        }
        assert!(remote_path("etc").is_err() && remote_path("/etc\0").is_err() && remote_path("/etc").is_ok());
        assert_eq!((join("/", "a"), join("/b", "a")), ("/a".into(), "/b/a".into()));
        assert_eq!((base("/a/b/"), base("/")), ("b", ""));
    }

    #[test]
    fn numbering_and_modes() {
        assert_eq!(numbered("a.tar.gz", 2), "a.tar (2).gz");
        assert_eq!(numbered(".bashrc", 2), ".bashrc (2)");
        assert_eq!(numbered("Makefile", 3), "Makefile (3)");
        assert_eq!(mode_text(0o100755), "rwxr-xr-x");
        assert_eq!(mode_text(0o640), "rw-r-----");
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        assert_eq!(free_local(d.path(), "a.txt"), d.path().join("a (2).txt"));
    }
}
