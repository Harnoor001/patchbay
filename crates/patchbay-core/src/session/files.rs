//! Browsing files and copying them between this computer and servers, or from one server to another.
//!
//! Rules this module keeps:
//! - a file is written under a temporary name and moved into place only when it is complete;
//! - nothing is replaced without being asked to;
//! - names from a server never decide where on this computer something is written;
//! - links to folders are not followed, so a copy or a delete stays inside the folder it was given;
//! - private keys on this computer are never sent anywhere.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use futures::{StreamExt, TryStreamExt, stream};
use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use russh_sftp::client::{Config, SftpSession};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
pub use super::disk::Kind;
use super::disk::{Disk, Meta, Reader, Writer, oops};
use super::ftp::Ftp;
use super::here;
use super::scp::{self, Commands};
use super::shell::End;
use super::{Event, Sink};
use crate::error::{AppError, Code, Result};
use crate::model::new_id;
use crate::validate::is_device;

const PART: &str = ".patchbay-part";
const CHUNK: usize = 256 * 1024;
/// Files copied at the same time within one transfer.
const SIDE_BY_SIDE: usize = 4;
/// Fewer where every file needs a channel of its own.
const SIDE_BY_SIDE_SHELL: usize = 2;
const MAX_ENTRIES: usize = 20_000;
const MAX_EDIT: u64 = 20 * 1024 * 1024;
/// From this size on, a copy within one server is left to the server.
const WORTH_CP: u64 = 1024 * 1024;
const MAX_DEPTH: usize = 128;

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
    pub hidden: bool,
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
    /// It goes to a server. Otherwise it comes to this computer.
    pub upload: bool,
    /// The names of the two places, and the folder it goes into. Empty for this computer.
    pub from: String,
    pub to: String,
    pub dir: String,
    pub state: State,
    pub files: usize,
    pub done: u64,
    pub total: u64,
    /// Bytes in a second, lately.
    pub rate: u64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    #[default]
    Ask,
    Replace,
    KeepBoth,
    /// Leaves what is there alone, and copies only what is missing.
    Skip,
}

/// One end of a copy.
pub struct Side {
    pub disk: Disk,
    /// What the user calls it. Empty for this computer.
    pub name: String,
    /// The host it is on. Empty for this computer.
    pub host: String,
    /// For work the server can do by itself.
    conn: Weak<Connection>,
    stop: CancellationToken,
}

impl Side {
    fn here(stop: CancellationToken) -> Arc<Self> {
        Arc::new(Self { disk: Disk::Here, name: String::new(), host: String::new(), conn: Weak::new(), stop })
    }

    pub fn is_here(&self) -> bool {
        self.disk.is_here()
    }

    fn called(&self) -> &str {
        if self.is_here() { "this computer" } else { &self.name }
    }
}

/// The files of one place, for as long as a list of them is open.
pub struct Files {
    pub side: Arc<Side>,
    home: String,
    sink: Arc<dyn Sink>,
    running: Mutex<HashMap<String, CancellationToken>>,
    /// Where finished copies went on this computer, so they can be shown there.
    places: Mutex<HashMap<String, PathBuf>>,
}

// ---- names and paths -------------------------------------------------------------------------

/// Checks a path that came from the UI.
pub fn full_path(p: &str) -> Result<&str> {
    if !p.starts_with('/') || p.contains('\0') || p.len() > 4096 {
        return Err(AppError::invalid(if cfg!(windows) { r"That is not a full path. On a server it starts with a slash, and on this PC with a drive, such as C:\." } else { "That is not a full path. It has to start with a slash." }));
    }
    Ok(p)
}

fn plain_name(n: &str) -> Result<&str> {
    if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\0']) || n.len() > 255 {
        return Err(AppError::invalid("That name cannot be used for a file or folder."));
    }
    Ok(n)
}

/// The same for a name on this computer. Windows takes some of them for something else.
fn name_for<'a>(disk: &Disk, n: &'a str) -> Result<&'a str> {
    let n = plain_name(n)?;
    if cfg!(windows) && disk.is_here() && local_name(n) != n {
        return Err(AppError::invalid("Windows does not allow that name for a file or folder."));
    }
    Ok(n)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub(super) fn base(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

pub(super) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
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

/// The first of those names that nothing on the disk has.
async fn free_name(disk: &Disk, dir: &str, name: &str) -> Result<String> {
    for n in 1..10_000 {
        let name = numbered(name, n);
        if disk.look(&join(dir, &name)).await.map_err(|e| oops(&format!("look at {name}"), &e))?.is_none() {
            return Ok(name);
        }
    }
    Err(AppError::invalid("There are too many copies of that already."))
}

fn mode_text(mode: u32) -> String {
    (0..9).rev().map(|b| if mode >> b & 1 == 1 { ['x', 'w', 'r'][b % 3] } else { '-' }).collect()
}

// ---- progress --------------------------------------------------------------------------------

struct Progress {
    now: Mutex<Meter>,
    sink: Arc<dyn Sink>,
}

struct Meter {
    transfer: Transfer,
    told: Instant,
    /// When the speed was last worked out, and how much had been copied then.
    mark: (Instant, u64),
}

impl Progress {
    fn change(&self, urgent: bool, f: impl FnOnce(&mut Transfer)) {
        let mut g = self.now.lock().unwrap();
        f(&mut g.transfer);
        let since = g.mark.0.elapsed();
        if since > Duration::from_millis(900) {
            let fresh = (g.transfer.done.saturating_sub(g.mark.1) as f64 / since.as_secs_f64()) as u64;
            g.transfer.rate = if g.transfer.rate == 0 { fresh } else { (g.transfer.rate * 3 + fresh * 2) / 5 };
            g.mark = (Instant::now(), g.transfer.done);
        }
        if urgent || g.told.elapsed() > Duration::from_millis(100) {
            g.told = Instant::now();
            self.sink.event(Event::Transfer { transfer: g.transfer.clone() });
        }
    }

    fn moved(&self, n: u64) {
        self.change(false, |t| t.done += n);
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

/// What to copy, from where to where.
struct Order {
    from: Arc<Side>,
    to: Arc<Side>,
    how: OnConflict,
    /// Unfinished files to clear away, also when the copy is stopped and simply dropped.
    litter: Mutex<Vec<String>>,
    /// Files that were there already and stayed as they were.
    kept: AtomicUsize,
}

impl Order {
    fn new(from: Arc<Side>, to: Arc<Side>, how: OnConflict) -> Arc<Self> {
        Arc::new(Self { from, to, how, litter: Mutex::default(), kept: AtomicUsize::new(0) })
    }

    fn doing(&self, name: &str) -> String {
        let verb = match (self.from.is_here(), self.to.is_here()) {
            (true, false) => "upload",
            (false, true) => "download",
            _ => "copy",
        };
        format!("{verb} {name}")
    }

    /// What a file from the other side is called on this one.
    fn name_there(&self, name: &str) -> String {
        if self.to.is_here() && !self.from.is_here() { local_name(name) } else { name.to_string() }
    }

    /// Works out what goes where, and makes the folders for it.
    async fn plan(&self, paths: &[String], dir: &str) -> Result<Plan> {
        let mut plan = Plan::default();
        for p in paths {
            let found = self.from.disk.look(p).await.and_then(|m| m.ok_or_else(|| std::io::ErrorKind::NotFound.into()));
            let meta = found.map_err(|e| oops(&format!("read {}", base(p)), &e))?;
            let mut name = self.name_there(base(p));
            let there = self.to.disk.look(&join(dir, &name)).await.map_err(|e| oops(&self.doing(&name), &e))?;
            if there.is_some() {
                match self.how {
                    OnConflict::Ask => return Err(taken(&name)),
                    OnConflict::KeepBoth => name = free_name(&self.to.disk, dir, &name).await?,
                    OnConflict::Replace | OnConflict::Skip => {}
                }
            }
            if self.from.host == self.to.host && meta.kind == Kind::Folder {
                let real = async |p: &str| self.from.disk.real(p).await.map_err(|e| oops(&format!("read {}", base(p)), &e));
                let (a, b) = (real(p).await?, real(dir).await?);
                if b == a || b.starts_with(&join(&a, "")) {
                    return Err(AppError::invalid(format!("\u{201c}{name}\u{201d} cannot be copied into itself.")));
                }
            }
            self.plan_one(p.clone(), join(dir, &name), meta, &mut plan).await?;
        }
        Ok(plan)
    }

    async fn plan_one(&self, from: String, to: String, meta: Meta, plan: &mut Plan) -> Result<()> {
        // The top one was chosen by the user, so there a link to a folder counts as the folder.
        let mut open = vec![(from, to, meta, 0)];
        while let Some((from, to, meta, depth)) = open.pop() {
            if meta.kind == Kind::Folder && (depth == 0 || !meta.link) {
                if depth > MAX_DEPTH {
                    return Err(AppError::invalid("There are folders inside folders without end there."));
                }
                match self.to.disk.look(&to).await.map_err(|e| oops("make a folder", &e))? {
                    Some(m) if m.kind == Kind::Folder => {}
                    Some(_) => return Err(self.mismatch(base(&to), "a file", "a folder")),
                    None => self.to.disk.make_folder(&to).await.map_err(|e| oops("make a folder", &e))?,
                }
                let (inside, _) = self.from.disk.inside(&from, usize::MAX).await.map_err(|e| oops(&format!("open {}", base(&from)), &e))?;
                // Two names on a server can be one name here, where big and small letters are the same.
                let mut used = HashSet::new();
                for (name, meta) in inside {
                    if name.contains('\u{fffd}') {
                        plan.skipped += 1;
                        continue;
                    }
                    if self.from.is_here() && name == ".DS_Store" {
                        continue;
                    }
                    let mut there = self.name_there(&name);
                    if self.to.is_here() {
                        let plain = there.clone();
                        for n in 2.. {
                            if used.insert(there.to_lowercase()) {
                                break;
                            }
                            there = numbered(&plain, n);
                        }
                    }
                    open.push((join(&from, &name), join(&to, &there), meta, depth + 1));
                }
            } else if meta.kind == Kind::File {
                if self.from.is_here() && !self.to.is_here() {
                    // Reads small text files only, so this costs little even for a large folder.
                    if here::native(&from).is_ok_and(|p| matches!(crate::keys::inspect_private(&p), Ok(Some(_)))) {
                        if depth == 0 {
                            return Err(AppError::new(Code::NotAllowed, format!("\u{201c}{}\u{201d} is a private key. Patchbay never sends private keys anywhere.", base(&to))));
                        }
                        plan.keys += 1;
                        continue;
                    }
                }
                plan.jobs.push(Job { from, to, size: meta.size, mode: meta.mode.map(|m| m & 0o777), modified: meta.modified });
            } else {
                plan.skipped += 1;
            }
        }
        Ok(())
    }

    fn mismatch(&self, name: &str, there: &str, here: &str) -> AppError {
        AppError::new(Code::Conflict, format!("\u{201c}{name}\u{201d} is {there} on {} and {here} on {}.", self.to.called(), self.from.called()))
    }

    async fn copy_all(&self, plan: Plan, progress: &Progress) -> Result<Option<String>> {
        let (files, total) = (plan.jobs.len(), plan.jobs.iter().map(|j| j.size).sum());
        progress.change(true, |t| (t.state, t.files, t.total) = (State::Running, files, total));
        let shell = matches!(self.from.disk, Disk::Shell(_)) || matches!(self.to.disk, Disk::Shell(_));
        let at_once = if shell { SIDE_BY_SIDE_SHELL } else { SIDE_BY_SIDE };
        let results: Vec<Result<()>> = stream::iter(plan.jobs).map(|j| self.carry(j, progress)).buffer_unordered(at_once).collect().await;
        let mut bad: Vec<AppError> = results.into_iter().filter_map(Result::err).collect();
        let mut left = vec![];
        let mut say = |n: usize, one: &str, many: &str| match n {
            0 => {}
            1 => left.push(one.to_string()),
            n => left.push(format!("{n} {many}")),
        };
        say(self.kept.load(Ordering::Relaxed), "1 file was already there and stayed as it was.", "files were already there and stayed as they were.");
        say(plan.skipped, "1 link or special file was left out.", "links or special files were left out.");
        say(plan.keys, "1 private key was left out, because keys stay on this computer.", "private keys were left out, because keys stay on this computer.");
        match bad.len() {
            0 => Ok((!left.is_empty()).then(|| left.join(" "))),
            1 => Err(bad.remove(0)),
            n => Err(AppError { message: format!("{n} of {files} files were not copied. The first: {}", bad[0].message), ..bad.remove(0) }),
        }
    }

    /// Copies one file.
    async fn carry(&self, job: Job, progress: &Progress) -> Result<()> {
        let (from, to) = (&self.from.disk, &self.to.disk);
        let name = base(&job.to).to_string();
        let doing = self.doing(&name);
        let bad = |e: std::io::Error| oops(&doing, &e);
        let (mut target, mut mode, mut owner) = (job.to.clone(), job.mode, None);
        if let Some(old) = to.look(&target).await.map_err(bad)? {
            match self.how {
                OnConflict::Replace if old.kind == Kind::Folder => return Err(self.mismatch(&name, "a folder", "a file")),
                OnConflict::Replace => {
                    if old.link && old.kind == Kind::File {
                        // Replace what the link leads to, and keep the link.
                        target = to.real(&target).await.map_err(bad)?;
                    }
                    (mode, owner) = (old.mode.or(mode), old.owner);
                }
                OnConflict::Skip => {
                    self.kept.fetch_add(1, Ordering::Relaxed);
                    progress.moved(job.size);
                    return Ok(());
                }
                // It has come up since the plan was made.
                OnConflict::Ask | OnConflict::KeepBoth => target = join(folder_of(&target), &free_name(to, folder_of(&target), &name).await?),
            }
        }
        // Short, so a long name does not go over the limit.
        let part = format!("{}/.{}{PART}", folder_of(&target), &new_id()[..8]);
        let mut guard = Part { litter: &self.litter, path: Some(part.clone()) };
        let mut dated = None;
        if !self.by_itself(&job, &part, progress).await.map_err(bad)? {
            let mut size = job.size;
            if matches!(to, Disk::Shell(_)) {
                // This has to be right to the byte, and planning may have been a while ago.
                size = from.look(&job.from).await.map_err(bad)?.map_or(size, |m| m.size);
            }
            let (mut source, mut out);
            if from.rank() > 0 && from.rank() == to.rank() {
                // FTP cannot copy by itself, and the server may not allow a second connection for it.
                let mut halfway = scratch().map_err(bad)?;
                source = from.read(&job.from).await.map_err(bad)?;
                let mut into = Writer::Here(tokio::fs::File::from_std(halfway.try_clone().map_err(bad)?));
                pour(&mut source, &mut into, |n| progress.moved(n / 2)).await.map_err(bad)?;
                into.finish().await.map_err(bad)?;
                dated = source.dated();
                std::io::Seek::rewind(&mut halfway).map_err(bad)?;
                source = Reader::Here(tokio::fs::File::from_std(halfway));
                out = to.write(&part, size).await.map_err(bad)?;
                pour(&mut source, &mut out, |n| progress.moved(n - n / 2)).await.map_err(bad)?;
            } else {
                // Always in the same order, so that copies in both directions do not wait for each other.
                if to.rank() < from.rank() {
                    out = to.write(&part, size).await.map_err(bad)?;
                    source = from.read(&job.from).await.map_err(bad)?;
                } else {
                    source = from.read(&job.from).await.map_err(bad)?;
                    out = to.write(&part, size).await.map_err(bad)?;
                }
                dated = source.dated();
                pour(&mut source, &mut out, |n| progress.moved(n)).await.map_err(bad)?;
            }
            out.finish().await.map_err(bad)?;
        }
        if let Some(owner) = owner {
            // Matters when root replaces a file that belongs to someone else.
            to.give(&part, owner).await;
        }
        // Lists are not always exact about the time.
        to.stamp(&part, mode, job.modified.and(dated).or(job.modified)).await;
        if self.to.is_here() && self.how != OnConflict::Replace && to.look(&target).await.map_err(bad)?.is_some() {
            target = join(folder_of(&target), &free_name(to, folder_of(&target), &name).await?);
        }
        to.rename(&part, &target).await.map_err(bad)?;
        guard.path = None;
        Ok(())
    }

    /// A large file that stays on one server does not have to come here and go back. Says whether
    /// the server has done it.
    async fn by_itself(&self, job: &Job, part: &str, progress: &Progress) -> std::io::Result<bool> {
        let Some(conn) = self.to.conn.upgrade().filter(|c| job.size >= WORTH_CP && self.from.conn.upgrade().is_some_and(|x| x.identity == c.identity)) else {
            return Ok(false);
        };
        let copy = scp::command("cp \"$1\" \"$2\"", &[&job.from, part]);
        let work = conn.exec(&copy, &[], Duration::from_secs(6 * 3600));
        tokio::pin!(work);
        let mut seen = 0;
        let done = loop {
            tokio::select! {
                r = &mut work => break r,
                () = tokio::time::sleep(Duration::from_millis(500)) => {
                    if let Ok(Some(m)) = self.to.disk.look(part).await {
                        progress.moved(m.size.saturating_sub(seen));
                        seen = seen.max(m.size);
                    }
                }
            }
        };
        match done {
            Ok(o) if o.ok() => {
                progress.moved(job.size.saturating_sub(seen));
                Ok(true)
            }
            Ok(o) if matches!(self.to.disk, Disk::Shell(_)) => Err(scp::said(&o.stderr)),
            _ => {
                progress.change(false, |t| t.done = t.done.saturating_sub(seen));
                let _ = self.to.disk.remove_file(part).await;
                Ok(false)
            }
        }
    }
}

async fn pour(from: &mut Reader, to: &mut Writer, moved: impl Fn(u64)) -> std::io::Result<()> {
    let mut buf = vec![0u8; CHUNK];
    while let n @ 1.. = from.read(&mut buf).await? {
        to.write_all(&buf[..n]).await?;
        moved(n as u64);
    }
    Ok(())
}

/// A file on this computer that has no name, so that it is gone as soon as it is not used.
fn scratch() -> std::io::Result<std::fs::File> {
    let path = std::env::temp_dir().join(format!("patchbay-{}", new_id()));
    let mut how = std::fs::OpenOptions::new();
    how.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
        let f = how.open(&path)?;
        std::fs::remove_file(&path)?;
        Ok(f)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE};
        // Nothing else can open it, and Windows removes it with the last handle, even after a crash.
        how.share_mode(0).attributes(FILE_ATTRIBUTE_TEMPORARY).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(&path)
    }
}

fn taken(name: &str) -> AppError {
    AppError::new(Code::Conflict, format!("There is already something called \u{201c}{name}\u{201d} here."))
}

/// An unfinished file. Marked for clearing away unless it was moved into place.
struct Part<'a> {
    litter: &'a Mutex<Vec<String>>,
    path: Option<String>,
}

impl Drop for Part<'_> {
    fn drop(&mut self) {
        self.litter.lock().unwrap().extend(self.path.take());
    }
}

// ---- the session -----------------------------------------------------------------------------

/// Asks for SFTP on the channel. `None` if the server does not have it.
async fn sftp(mut channel: Channel<Msg>) -> Option<(SftpSession, String)> {
    channel.request_subsystem(true, "sftp").await.ok()?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => return None,
            Some(_) => {}
        }
    }
    start_sftp(channel).await
}

/// Speaks SFTP to whatever is at the other end of the channel.
pub async fn start_sftp(channel: Channel<Msg>) -> Option<(SftpSession, String)> {
    // Slow links need time for what is already queued. A dead one is noticed by the keepalive.
    let config = Config { request_timeout_secs: 180, ..Config::default() };
    let s = SftpSession::new_with_config(channel.into_stream(), config).await.ok()?;
    let home = s.canonicalize(".").await.ok()?;
    Some((s, home))
}

/// Opens the files of a server and serves until the session is closed.
pub async fn run(
    conn: &Arc<Connection>,
    channel: Channel<Msg>,
    (host, name): (&str, &str),
    place: &Mutex<Option<Arc<Files>>>,
    stop: &CancellationToken,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    let (disk, home) = match sftp(channel).await {
        Some((s, home)) => (Disk::Sftp(s), home),
        None => {
            let (c, home) = Commands::open(conn).await.ok_or_else(|| {
                AppError::new(Code::ChannelRefused, "Signed in, but this server does not offer file transfer.")
                    .hint("It needs the sftp subsystem, which most SSH servers have switched on, or an account that may run commands.")
            })?;
            (Disk::Shell(c), home)
        }
    };
    let side = Side { disk, name: name.into(), host: host.into(), conn: Arc::downgrade(conn), stop: stop.child_token() };
    serve(conn.ended(), side, home, place, stop, sink, ready).await
}

/// The files of a server that has only FTP.
pub async fn run_ftp(
    ftp: &Arc<Ftp>,
    home: String,
    (host, name): (&str, &str),
    place: &Mutex<Option<Arc<Files>>>,
    stop: &CancellationToken,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    let side = Side { disk: Disk::Ftp(ftp.clone()), name: name.into(), host: host.into(), conn: Weak::new(), stop: stop.child_token() };
    serve(ftp.ended(), side, home, place, stop, sink, ready).await
}

/// The same as another user, for whom SFTP is already open.
pub async fn run_as(
    conn: &Arc<Connection>,
    (sftp, home): (SftpSession, String),
    (host, name): (&str, String),
    place: &Mutex<Option<Arc<Files>>>,
    stop: &CancellationToken,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    // Without the connection, because commands on it would run as the user who signed in.
    let side = Side { disk: Disk::Sftp(sftp), name, host: host.into(), conn: Weak::new(), stop: stop.child_token() };
    serve(conn.ended(), side, home, place, stop, sink, ready).await
}

async fn serve(
    ended: impl Future<Output = String>,
    side: Side,
    home: String,
    place: &Mutex<Option<Arc<Files>>>,
    stop: &CancellationToken,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    let files = Files::new(Arc::new(side), home, sink.clone());
    *place.lock().unwrap() = Some(files.clone());
    ready();
    let end = tokio::select! {
        why = ended => End::Lost(why),
        () = stop.cancelled() => End::ByUser,
    };
    *place.lock().unwrap() = None;
    files.wind_up(matches!(end, End::Lost(_))).await;
    Ok(end)
}

/// The files of this computer, until the session is closed.
pub async fn run_here(home: &Path, place: &Mutex<Option<Arc<Files>>>, stop: &CancellationToken, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let home = home.canonicalize().map_err(|e| AppError::io("open your home folder", &e))?;
    let files = Files::new(Side::here(stop.child_token()), here::shown(&home)?, sink.clone());
    *place.lock().unwrap() = Some(files.clone());
    ready();
    stop.cancelled().await;
    *place.lock().unwrap() = None;
    files.wind_up(false).await;
    Ok(End::ByUser)
}

impl Files {
    fn new(side: Arc<Side>, home: String, sink: Arc<dyn Sink>) -> Arc<Self> {
        Arc::new(Self { side, home, sink, running: Mutex::default(), places: Mutex::default() })
    }

    /// Stops what is running, and gives it a moment to clear away what it had not finished.
    async fn wind_up(&self, lost: bool) {
        self.side.stop.cancel();
        for _ in 0..40 {
            if lost || self.running.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub async fn list(&self, path: Option<&str>) -> Result<Listing> {
        let disk = &self.side.disk;
        let explain = |e: AppError| {
            let private = self.side.is_here() && e.message.contains("did not give permission") && cfg!(target_os = "macos");
            if private { e.hint("To allow it, open System Settings, then Privacy & Security, then Files & Folders.") } else { e }
        };
        let path = match path {
            None => self.home.clone(),
            Some(p) if disk.is_here() => disk.real(full_path(&here::typed(p))?).await.map_err(|e| explain(oops("open that folder", &e)))?,
            Some(p) => disk.real(full_path(p)?).await.map_err(|e| explain(oops("open that folder", &e)))?,
        };
        let (found, cut) = disk.inside(&path, MAX_ENTRIES).await.map_err(|e| explain(oops(&format!("open {}", if path == "/" { "/" } else { base(&path) }), &e)))?;
        let hidden = if disk.is_here() { here::hidden(&path) } else { HashSet::new() };
        let entries = found
            .into_iter()
            .map(|(name, m)| Entry {
                odd: name.contains('\u{fffd}') || plain_name(&name).is_err(),
                hidden: name.starts_with('.') || hidden.contains(&name),
                name,
                kind: m.kind,
                link: m.link,
                size: m.size,
                modified: m.modified,
                mode: m.mode.map(mode_text).unwrap_or_default(),
            })
            .collect();
        Ok(Listing { path, entries, cut })
    }

    /// What the server says now, not what it said a moment ago.
    async fn look_again(&self, path: &str) -> Option<Meta> {
        self.side.disk.look_again(path).await.ok().flatten()
    }

    async fn look(&self, path: &str) -> Result<Option<Meta>> {
        self.side.disk.look(path).await.map_err(|e| oops(&format!("look at {}", base(path)), &e))
    }

    pub async fn make_folder(&self, dir: &str, name: &str) -> Result<()> {
        let path = join(full_path(dir)?, name_for(&self.side.disk, name.trim())?);
        if self.look(&path).await?.is_some() {
            return Err(taken(name.trim()));
        }
        self.side.disk.make_folder(&path).await.map_err(|e| oops("make the folder", &e))
    }

    pub async fn rename(&self, dir: &str, from: &str, to: &str) -> Result<()> {
        let dir = full_path(dir)?;
        let (a, b) = (join(dir, plain_name(from)?), join(dir, name_for(&self.side.disk, to.trim())?));
        if a == b {
            return Ok(());
        }
        // A disk on a Mac or on Windows takes `a` and `A` for the same name, and that is no reason to refuse.
        let letters_only = self.side.is_here() && a.to_lowercase() == b.to_lowercase();
        if !letters_only && self.look(&b).await?.is_some() {
            return Err(taken(to.trim()));
        }
        self.side.disk.rename(&a, &b).await.map_err(|e| oops(&format!("rename {from}"), &e))
    }

    /// Deletes files and whole folders. A link is deleted, not what it leads to. On this computer
    /// things go to the Bin or Recycle Bin instead, which is not done here.
    pub async fn delete(&self, paths: &[String]) -> Result<usize> {
        let disk = &self.side.disk;
        if disk.is_here() {
            return Err(AppError::invalid("Files on this computer are not deleted this way."));
        }
        let mut gone = 0;
        for p in paths {
            plain_name(base(full_path(p)?))?;
            let Some(meta) = self.look(p).await? else { continue };
            if !meta.is_real_folder() {
                disk.remove_file(p).await.map_err(|e| oops(&format!("delete {}", base(p)), &e))?;
                gone += 1;
                continue;
            }
            if let Disk::Shell(s) = disk {
                gone += s.remove_tree(p).await.map_err(|e| oops(&format!("delete {}", base(p)), &e))?;
                continue;
            }
            // Folders are listed before what is in them, so they are removed in reverse.
            let (mut open, mut folders) = (vec![p.clone()], vec![]);
            while let Some(dir) = open.pop() {
                let (inside, _) = disk.inside(&dir, usize::MAX).await.map_err(|e| oops(&format!("open {}", base(&dir)), &e))?;
                let mut leaves = vec![];
                for (name, m) in inside {
                    if m.is_real_folder() { open.push(join(&dir, &name)) } else { leaves.push(join(&dir, &name)) }
                }
                gone += leaves.len();
                stream::iter(leaves)
                    .map(|f| async move {
                        if self.side.stop.is_cancelled() {
                            return Err(AppError::cancelled());
                        }
                        disk.remove_file(&f).await.map_err(|e| oops(&format!("delete {}", base(&f)), &e))
                    })
                    .buffer_unordered(16)
                    .try_collect::<Vec<()>>()
                    .await?;
                folders.push(dir);
            }
            for dir in folders.iter().rev() {
                disk.remove_folder(dir).await.map_err(|e| oops(&format!("delete {}", base(dir)), &e))?;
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

    // ---- copying -----------------------------------------------------------------------------

    /// Runs a copy in the background and reports on it. Returns its id.
    fn start<F, Fut>(self: &Arc<Self>, order: &Arc<Order>, name: String, dir: String, work: F) -> String
    where
        F: FnOnce(Arc<Progress>, String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<String>>> + Send,
    {
        let id = new_id();
        let (from, to) = (order.from.name.clone(), order.to.name.clone());
        let transfer = Transfer { id: id.clone(), name, upload: !order.to.is_here(), from, to, dir, state: State::Counting, files: 0, done: 0, total: 0, rate: 0, note: None };
        let now = Instant::now();
        let progress = Arc::new(Progress { now: Mutex::new(Meter { transfer, told: now, mark: (now, 0) }), sink: self.sink.clone() });
        progress.change(true, |_| {});
        let stop = self.side.stop.child_token();
        self.running.lock().unwrap().insert(id.clone(), stop.clone());
        let (me, key, order) = (self.clone(), id.clone(), order.clone());
        tokio::spawn(async move {
            let ended = |side: &Side| AppError::new(Code::ConnectionLost, format!("{} was disconnected before everything was copied.", side.called()));
            let done = tokio::select! {
                biased;
                () = stop.cancelled() => Err(AppError::cancelled()),
                () = order.from.stop.cancelled() => Err(ended(&order.from)),
                () = order.to.stop.cancelled() => Err(ended(&order.to)),
                r = work(progress.clone(), key.clone()) => r,
            };
            let litter = std::mem::take(&mut *order.litter.lock().unwrap());
            for p in litter {
                let _ = tokio::time::timeout(Duration::from_secs(3), order.to.disk.remove_file(&p)).await;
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

    /// Copies between two sides and reports to this list, which is one of them.
    fn copy(self: &Arc<Self>, from: Arc<Side>, to: Arc<Side>, paths: Vec<String>, dir: String, how: OnConflict) -> Result<String> {
        full_path(&dir)?;
        for p in &paths {
            plain_name(base(full_path(p)?))?;
        }
        let first = paths.first().ok_or_else(|| AppError::invalid("Choose something to copy."))?;
        let name = if paths.len() < 2 { base(first).to_string() } else { format!("{} and {} more", base(first), paths.len() - 1) };
        let order = Order::new(from, to, how);
        let (me, o) = (self.clone(), order.clone());
        Ok(self.start(&order, name, dir.clone(), move |progress, id| async move {
            let plan = o.plan(&paths, &dir).await?;
            let shown = plan.jobs.iter().map(|j| j.to.as_str()).min().and_then(|p| {
                let rest = p.strip_prefix(&join(&dir, ""))?;
                Some(join(&dir, rest.split('/').next()?))
            });
            let note = o.copy_all(plan, &progress).await?;
            if o.to.is_here() {
                me.places.lock().unwrap().extend(here::native(&shown.unwrap_or(dir)).ok().map(|p| (id, p)));
            }
            Ok(note)
        }))
    }

    /// Copies from this list into a folder of another one, which then reports on it.
    pub fn copy_to(&self, to: &Arc<Files>, paths: Vec<String>, dir: String, how: OnConflict) -> Result<String> {
        to.copy(self.side.clone(), to.side.clone(), paths, dir, how)
    }

    pub fn download(self: &Arc<Self>, paths: Vec<String>, into: &Path) -> Result<String> {
        std::fs::create_dir_all(into).map_err(|e| AppError::io("use that folder", &e))?;
        self.copy(self.side.clone(), Side::here(CancellationToken::new()), paths, here::shown(into)?, OnConflict::KeepBoth)
    }

    pub fn upload(self: &Arc<Self>, paths: &[PathBuf], dir: String, how: OnConflict) -> Result<String> {
        let paths = paths.iter().map(|p| here::shown(p)).collect::<Result<_>>()?;
        self.copy(Side::here(CancellationToken::new()), self.side.clone(), paths, dir, how)
    }

    /// Which of these names are already in the folder.
    pub async fn conflicts<'a>(&self, names: impl IntoIterator<Item = &'a str>, dir: &str) -> Result<Vec<String>> {
        full_path(dir)?;
        let mut out = vec![];
        for n in names {
            let name = if self.side.is_here() { local_name(base(n)) } else { base(n).to_string() };
            if self.look(&join(dir, plain_name(&name)?)).await?.is_some() {
                out.push(name);
            }
        }
        Ok(out)
    }

    // ---- editing -----------------------------------------------------------------------------

    /// Fetches a text file for an editor on this computer and sends it back each time it is saved.
    /// A file that is here already is simply opened.
    pub async fn edit(self: &Arc<Self>, path: &str, dir: &Path) -> Result<PathBuf> {
        let name = plain_name(base(full_path(path)?))?.to_string();
        let doing = format!("open {name}");
        let bad = |e: std::io::Error| oops(&doing, &e);
        let meta = self.look(path).await?.filter(|m| m.kind == Kind::File).ok_or_else(|| AppError::invalid("Only ordinary files can be edited."))?;
        let instead = if self.side.is_here() { if cfg!(windows) { "Open it from File Explorer instead." } else { "Open it from the Finder instead." } } else { "Download it instead." };
        if meta.size > MAX_EDIT {
            return Err(AppError::invalid("That file is too large to edit this way.").hint(instead));
        }
        let (mut source, mut bytes, mut buf) = (self.side.disk.read(path).await.map_err(bad)?, vec![], vec![0u8; CHUNK]);
        while let n @ 1.. = source.read(&mut buf).await.map_err(bad)? {
            bytes.extend_from_slice(&buf[..n]);
            if bytes.len() as u64 > MAX_EDIT {
                return Err(AppError::invalid("That file is too large to edit this way.").hint(instead));
            }
        }
        if bytes.contains(&0) {
            return Err(AppError::invalid(format!("\u{201c}{name}\u{201d} is not a text file.")).hint(instead));
        }
        if self.side.is_here() {
            return here::native(path).map_err(bad);
        }
        let dir = dir.join(new_id());
        crate::files::create_private_dir(&dir).map_err(|e| AppError::io(&doing, &e))?;
        let local = dir.join(local_name(&name));
        crate::files::write_new(&local, &bytes, 0o600).map_err(|e| AppError::io(&doing, &e))?;
        let first = stamp(&local);
        tokio::spawn(self.clone().watch(path.to_string(), local.clone(), first, Some((meta.modified, meta.size))));
        Ok(local)
    }

    async fn watch(self: Arc<Self>, remote: String, local: PathBuf, mut last: Stamp, mut theirs: Option<(Option<u32>, u64)>) {
        loop {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(700)) => {}
                () = self.side.stop.cancelled() => break,
            }
            let now = stamp(&local);
            // Editors may write in steps or swap the file, so wait until it holds still.
            if now.is_none() || now == last {
                continue;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            if stamp(&local) != now {
                continue;
            }
            last = now;
            let their = async || self.look_again(&remote).await.map(|m| (m.modified, m.size));
            let changed = their().await != theirs;
            let order = Order::new(Side::here(CancellationToken::new()), self.side.clone(), OnConflict::Replace);
            let (o, from, to, name) = (order.clone(), here::shown(&local), remote.clone(), base(&remote).to_string());
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.start(&order, name.clone(), folder_of(&remote).to_string(), move |progress, _| async move {
                if changed {
                    return Err(AppError::new(Code::Conflict, format!("\u{201c}{name}\u{201d} changed on the server after you opened it, so your version was not saved over it.")));
                }
                let mut plan = Plan::default();
                let from = from?;
                let meta = o.from.disk.look(&from).await.ok().flatten().ok_or_else(|| AppError::not_found("edited file"))?;
                o.plan_one(from, to, meta, &mut plan).await?;
                // The time on the server is what tells a later change apart.
                plan.jobs.iter_mut().for_each(|j| j.modified = None);
                let r = o.copy_all(plan, &progress).await;
                let _ = tx.send(());
                r.map(|_| Some("Saved to the server.".into()))
            });
            if rx.await.is_ok() {
                theirs = their().await;
            }
        }
        // The copy stays: the editor may still be open, with changes that never got out.
    }
}

/// What tells that the copy of a file was saved again.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(local: &Path) -> Stamp {
    let m = std::fs::metadata(local).ok()?;
    Some((m.modified().ok()?, m.len()))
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet(Mutex<Vec<Transfer>>);
    impl Sink for Quiet {
        fn event(&self, e: Event) {
            if let Event::Transfer { transfer } = e {
                self.0.lock().unwrap().push(transfer);
            }
        }
        fn data(&self, _: bytes::Bytes) {}
    }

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
            assert!(plain_name(bad).is_err());
        }
        assert!(full_path("etc").is_err() && full_path("/etc\0").is_err() && full_path("/etc").is_ok());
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
    }

    /// The whole way through, with this computer on both sides.
    #[tokio::test]
    async fn every_answer_to_a_name_that_is_taken() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let at = |n: &str| here::shown(&root.join(n)).unwrap();
        let sink = Arc::new(Quiet(Mutex::default()));
        let files = Files::new(Side::here(CancellationToken::new()), at(""), sink.clone());
        let put = |n: &str, s: &str| {
            std::fs::create_dir_all(root.join(n).parent().unwrap()).unwrap();
            std::fs::write(root.join(n), s).unwrap();
        };
        let get = |n: &str| std::fs::read_to_string(root.join(n)).unwrap_or_else(|_| "nothing".into());
        let run = async |paths: &[&str], how| {
            let id = files.copy_to(&files, paths.iter().map(|p| at(p)).collect(), at("to"), how).unwrap();
            loop {
                let t = sink.0.lock().unwrap().iter().rev().find(|t| t.id == id).cloned().unwrap();
                if !matches!(t.state, State::Counting | State::Running) {
                    return t;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        put("a.txt", "new");
        put("box/one", "new");
        put("box/two", "new");
        put("to/a.txt", "old");
        put("to/box/one", "old");
        assert_eq!(files.conflicts(["/x/a.txt", "/x/b.txt", "/x/box"], &at("to")).await.unwrap(), ["a.txt", "box"]);

        let t = run(&["a.txt"], OnConflict::Ask).await;
        assert!(t.state == State::Failed && t.note.unwrap().contains("already"));
        let t = run(&["a.txt", "box"], OnConflict::Skip).await;
        assert_eq!((t.state, t.note.as_deref()), (State::Done, Some("2 files were already there and stayed as they were.")));
        assert_eq!((get("to/a.txt"), get("to/box/one"), get("to/box/two")), ("old".into(), "old".into(), "new".into()));
        assert_eq!(run(&["a.txt", "box"], OnConflict::KeepBoth).await.state, State::Done);
        assert_eq!((get("to/a.txt"), get("to/a (2).txt"), get("to/box (2)/one"), get("to/box/one")), ("old".into(), "new".into(), "new".into(), "old".into()));
        let t = run(&["a.txt", "box"], OnConflict::Replace).await;
        assert_eq!((t.state, t.files, t.done, t.total, t.name.as_str()), (State::Done, 3, 9, 9, "a.txt and 1 more"));
        assert_eq!((get("to/a.txt"), get("to/box/one")), ("new".into(), "new".into()));

        // A folder does not become a file, or the other way round.
        put("clash/a.txt/x", "");
        let id = files.copy_to(&files, vec![at("a.txt")], at("clash"), OnConflict::Replace).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t = sink.0.lock().unwrap().iter().rev().find(|t| t.id == id).cloned().unwrap();
        assert!(t.state == State::Failed && t.note.unwrap().contains("is a folder on this computer"));
        // And nothing goes into itself.
        let id = files.copy_to(&files, vec![at("to")], at("to/box"), OnConflict::Ask).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t = sink.0.lock().unwrap().iter().rev().find(|t| t.id == id).cloned().unwrap();
        assert!(t.state == State::Failed && t.note.unwrap().contains("into itself"));
        let left: Vec<_> = glob::glob(&at("**/.*part")).unwrap().flatten().collect();
        assert!(left.is_empty(), "{left:?}");
        for bad in ["relative", "/", "/a/.."] {
            assert!(files.copy_to(&files, vec![bad.into()], at("to"), OnConflict::Ask).is_err(), "{bad}");
        }
    }
}
