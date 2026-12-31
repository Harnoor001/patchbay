//! A place that holds files: this computer, or a server over SFTP, plain commands or FTP. Everything
//! that browses or copies works the same on each of them.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use futures::{StreamExt, stream};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, StatusCode};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::ftp::{Fetch, Ftp, Store};
use super::here;
use super::scp::{Commands, Pull, Push};
use crate::error::{AppError, Code};
use crate::validate::printable;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Folder,
    File,
    /// A socket, device or link that leads nowhere.
    Other,
}

/// What is known about one entry. For a link, everything but `link` is about what it leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    pub link: bool,
    pub size: u64,
    /// The nine permission bits, and the three above them.
    pub mode: Option<u32>,
    /// Seconds since 1970.
    pub modified: Option<u32>,
    /// The numbers of its user and group, where they are known.
    pub owner: Option<(u32, u32)>,
}

impl Meta {
    /// A folder itself, not a link to one.
    pub fn is_real_folder(&self) -> bool {
        self.kind == Kind::Folder && !self.link
    }

    /// From the number that `stat` gives.
    pub fn from_mode(mode: u32, size: u64, modified: Option<u32>) -> Self {
        let kind = match mode & 0o170_000 {
            0o040_000 => Kind::Folder,
            0o100_000 => Kind::File,
            _ => Kind::Other,
        };
        Self { kind, link: mode & 0o170_000 == 0o120_000, size, mode: Some(mode & 0o7777), modified, owner: None }
    }
}

pub enum Disk {
    /// This computer.
    Here,
    Sftp(SftpSession),
    /// A server without SFTP, through its shell.
    Shell(Commands),
    Ftp(Arc<Ftp>),
}

// ---- errors ----------------------------------------------------------------------------------

/// What a command on the server complained about.
#[derive(Debug)]
pub struct Said(pub String);

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

/// A reason that is already in plain words.
#[derive(Debug)]
pub struct Why(pub String);

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Why {}

/// The connection went away.
#[derive(Debug)]
pub struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the connection was lost")
    }
}

impl std::error::Error for Gone {}

pub fn oops(doing: &str, e: &io::Error) -> AppError {
    let quoted = |s: &str| {
        let said = printable(s, 200).trim().to_string();
        if said.is_empty() || said == "Failure" { "the server refused".into() } else { format!("the server said \u{201c}{said}\u{201d}") }
    };
    let inner = e.get_ref();
    let (code, why) = if let Some(s) = inner.and_then(|x| x.downcast_ref::<SftpError>()) {
        match s {
            SftpError::Status(s) => (Code::Io, match s.status_code {
                StatusCode::PermissionDenied => "the server did not give permission".into(),
                StatusCode::NoSuchFile => "it is not there any more".into(),
                StatusCode::OpUnsupported => "the server does not support it".into(),
                _ => quoted(&s.error_message),
            }),
            SftpError::Timeout => (Code::Timeout, "the server took too long to answer".into()),
            SftpError::UnexpectedBehavior(_) => (Code::ConnectionLost, "the connection was lost".into()),
            _ => (Code::Io, "the server\u{2019}s answer was not understood".into()),
        }
    } else if let Some(Said(s)) = inner.and_then(|x| x.downcast_ref::<Said>()) {
        (Code::Io, if s.contains("ermission denied") {
            "the server did not give permission".into()
        } else if s.contains("o such file") {
            "it is not there any more".into()
        } else if s.contains("o space left") {
            "the server\u{2019}s disk is full".into()
        } else {
            quoted(s)
        })
    } else if let Some(Why(s)) = inner.and_then(|x| x.downcast_ref::<Why>()) {
        (Code::Io, s.clone())
    } else if inner.is_some_and(|x| x.is::<Gone>()) {
        (Code::ConnectionLost, "the connection was lost".into())
    } else if e.kind() == io::ErrorKind::StorageFull {
        (Code::Io, "this computer\u{2019}s disk is full".into())
    } else if e.kind() == io::ErrorKind::PermissionDenied && cfg!(target_os = "macos") {
        // macOS keeps some folders to itself until the user says otherwise.
        (Code::Io, "your Mac did not give permission".into())
    } else {
        return AppError::io(doing, e);
    };
    AppError::new(code, format!("Could not {doing}: {why}."))
}

// ---- the work --------------------------------------------------------------------------------

fn attributes(m: &FileAttributes, link: bool) -> Meta {
    let kind = if m.is_dir() { Kind::Folder } else if m.is_regular() { Kind::File } else { Kind::Other };
    Meta { kind, link, size: m.len(), mode: m.permissions.map(|p| p & 0o7777), modified: m.mtime, owner: m.uid.zip(m.gid) }
}

fn local_meta(m: &std::fs::Metadata, link: bool) -> Meta {
    let kind = if m.is_dir() { Kind::Folder } else if m.is_file() { Kind::File } else { Kind::Other };
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o7777);
    #[cfg(not(unix))]
    let mode = None;
    let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).and_then(|d| u32::try_from(d.as_secs()).ok());
    Meta { kind, link, size: m.len(), mode, modified, owner: None }
}

/// Looks at a local file. A link that leads nowhere is still something.
fn look_here(path: &Path, follow: bool) -> io::Result<Meta> {
    let own = path.symlink_metadata()?;
    let link = own.is_symlink();
    if !link {
        return Ok(local_meta(&own, false));
    }
    match path.metadata() {
        Ok(m) => Ok(local_meta(&m, true)),
        Err(e) if follow => Err(e),
        Err(_) => Ok(Meta { kind: Kind::Other, link, size: 0, mode: None, modified: None, owner: None }),
    }
}

/// File work on this computer can be slow, so it does not run where it would hold up the network.
async fn aside<T: Send + 'static>(f: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io::Error::other)?
}

fn no_file(e: &SftpError) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

impl Disk {
    pub fn is_here(&self) -> bool {
        matches!(self, Disk::Here)
    }

    /// The full path, with links and `..` worked out.
    pub async fn real(&self, path: &str) -> io::Result<String> {
        match self {
            Disk::Here if here::is_top(path) => Ok("/".into()),
            Disk::Here => {
                let p = tokio::fs::canonicalize(here::native(path)?).await?;
                here::shown(&p).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "its name is not valid text"))
            }
            Disk::Sftp(s) => Ok(s.canonicalize(path).await?),
            Disk::Shell(s) => s.real(path).await,
            Disk::Ftp(f) => f.real(path).await,
        }
    }

    /// `None` if there is nothing by that name.
    pub async fn look(&self, path: &str) -> io::Result<Option<Meta>> {
        match self {
            Disk::Here if here::is_top(path) => Ok(Some(Meta { kind: Kind::Folder, link: false, size: 0, mode: None, modified: None, owner: None })),
            Disk::Here => {
                let p = here::native(path)?;
                match aside(move || look_here(&p, false)).await {
                    Ok(m) => Ok(Some(m)),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e),
                }
            }
            Disk::Sftp(s) => {
                let own = match s.symlink_metadata(path).await {
                    Ok(m) => m,
                    Err(e) if no_file(&e) => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                if !own.is_symlink() {
                    return Ok(Some(attributes(&own, false)));
                }
                Ok(Some(attributes(&s.metadata(path).await.unwrap_or_else(|_| FileAttributes::empty()), true)))
            }
            Disk::Shell(s) => s.look(path).await,
            Disk::Ftp(f) => f.look(path, false).await,
        }
    }

    /// The same, for when an answer from a few seconds ago is not good enough.
    pub async fn look_again(&self, path: &str) -> io::Result<Option<Meta>> {
        match self {
            Disk::Ftp(f) => f.look(path, true).await,
            _ => self.look(path).await,
        }
    }

    /// Tells FTP servers apart. Zero for everything else.
    pub fn rank(&self) -> u64 {
        if let Disk::Ftp(f) = self { f.rank } else { 0 }
    }

    /// What is in a folder, at most `most` entries, and whether there was more.
    pub async fn inside(&self, dir: &str, most: usize) -> io::Result<(Vec<(String, Meta)>, bool)> {
        match self {
            Disk::Here if here::is_top(dir) => {
                let drive = Meta { kind: Kind::Folder, link: false, size: 0, mode: None, modified: None, owner: None };
                Ok((here::drives().into_iter().map(|d| (d, drive)).collect(), false))
            }
            Disk::Here => {
                let dir = here::native(dir)?;
                aside(move || {
                    let (mut all, mut cut) = (vec![], false);
                    for e in std::fs::read_dir(&dir)? {
                        let e = e?;
                        if all.len() == most {
                            cut = true;
                            break;
                        }
                        if let Ok(m) = look_here(&e.path(), false) {
                            all.push((e.file_name().to_string_lossy().into_owned(), m));
                        }
                    }
                    Ok((all, cut))
                })
                .await
            }
            Disk::Sftp(s) => {
                let mut all: Vec<_> = s.read_dir(dir).await?.collect();
                let cut = all.len() > most;
                all.truncate(most);
                let list = stream::iter(all)
                    .map(|e| async move {
                        let own = e.metadata();
                        let link = own.is_symlink();
                        let meta = if link { s.metadata(e.path()).await.unwrap_or_else(|_| FileAttributes::empty()) } else { own };
                        (e.file_name(), attributes(&meta, link))
                    })
                    .buffered(32)
                    .collect()
                    .await;
                Ok((list, cut))
            }
            Disk::Shell(_) | Disk::Ftp(_) => {
                let mut all = match self {
                    Disk::Ftp(f) => f.inside(dir).await?,
                    Disk::Shell(s) => s.inside(dir).await?,
                    _ => vec![],
                };
                let cut = all.len() > most;
                all.truncate(most);
                Ok((all, cut))
            }
        }
    }

    pub async fn make_folder(&self, path: &str) -> io::Result<()> {
        match self {
            Disk::Here => tokio::fs::create_dir(here::native(path)?).await,
            Disk::Sftp(s) => Ok(s.create_dir(path).await?),
            Disk::Shell(s) => s.run("mkdir \"$1\"", &[path]).await.map(drop),
            Disk::Ftp(f) => f.make_folder(path).await,
        }
    }

    /// Gives a file or folder another name. Whatever has that name already is replaced, so look first.
    pub async fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        match self {
            Disk::Here => tokio::fs::rename(here::native(from)?, here::native(to)?).await,
            Disk::Sftp(s) => {
                if s.posix_rename(from, to).await? {
                    return Ok(());
                }
                // Servers without the OpenSSH extension will not rename over a file.
                if s.symlink_metadata(to).await.is_ok() {
                    s.remove_file(to).await?;
                }
                Ok(s.rename(from, to).await?)
            }
            Disk::Shell(s) => s.run("mv -f \"$1\" \"$2\"", &[from, to]).await.map(drop),
            Disk::Ftp(f) => f.rename(from, to).await,
        }
    }

    /// Removes a file, or a link but not what it leads to.
    pub async fn remove_file(&self, path: &str) -> io::Result<()> {
        match self {
            Disk::Here => tokio::fs::remove_file(here::native(path)?).await,
            Disk::Sftp(s) => Ok(s.remove_file(path).await?),
            Disk::Shell(s) => s.run("rm -f \"$1\"", &[path]).await.map(drop),
            Disk::Ftp(f) => f.remove_file(path).await,
        }
    }

    /// Removes an empty folder.
    pub async fn remove_folder(&self, path: &str) -> io::Result<()> {
        match self {
            Disk::Here => tokio::fs::remove_dir(here::native(path)?).await,
            Disk::Sftp(s) => Ok(s.remove_dir(path).await?),
            Disk::Shell(s) => s.run("rmdir \"$1\"", &[path]).await.map(drop),
            Disk::Ftp(f) => f.remove_folder(path).await,
        }
    }

    pub async fn read(&self, path: &str) -> io::Result<Reader> {
        Ok(match self {
            Disk::Here => Reader::Here(tokio::fs::File::open(here::native(path)?).await?),
            Disk::Sftp(s) => Reader::Sftp(Box::new(s.open(path).await?)),
            Disk::Shell(s) => Reader::Shell(Box::new(s.pull(path).await?)),
            Disk::Ftp(f) => Reader::Ftp(Box::new(f.read(path).await?)),
        })
    }

    /// Starts a new file. Some servers have to know now how long it is going to be.
    pub async fn write(&self, path: &str, size: u64) -> io::Result<Writer> {
        Ok(match self {
            Disk::Here => Writer::Here(tokio::fs::OpenOptions::new().write(true).create_new(true).open(here::native(path)?).await?),
            Disk::Sftp(s) => Writer::Sftp(Box::new(s.create(path).await?)),
            Disk::Shell(s) => Writer::Shell(Box::new(s.push(path, size).await?)),
            Disk::Ftp(f) => Writer::Ftp(Box::new(f.write(path).await?)),
        })
    }

    /// Hands a new file to the user and group the old one had. Only root can, so it may not work.
    pub async fn give(&self, path: &str, (uid, gid): (u32, u32)) {
        if let Disk::Sftp(s) = self {
            let _ = s.set_metadata(path, FileAttributes { uid: Some(uid), gid: Some(gid), ..FileAttributes::empty() }).await;
        }
    }

    /// Gives a new file its permissions and its date. What cannot be set is left as it is.
    pub async fn stamp(&self, path: &str, mode: Option<u32>, modified: Option<u32>) {
        match self {
            Disk::Here => {
                let Ok(path) = here::native(path) else { return };
                let _ = aside(move || {
                    let f = std::fs::File::options().append(true).open(path)?;
                    if let Some(t) = modified {
                        f.set_modified(UNIX_EPOCH + Duration::from_secs(t.into()))?;
                    }
                    #[cfg(unix)]
                    if let Some(m) = mode {
                        // Its owner can always change it, and nobody else can.
                        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600 | m & 0o755))?;
                    }
                    Ok(())
                })
                .await;
            }
            Disk::Sftp(s) => {
                let meta = FileAttributes { permissions: mode, atime: modified, mtime: modified, ..FileAttributes::empty() };
                let _ = s.set_metadata(path, meta).await;
            }
            Disk::Shell(s) => s.stamp(path, mode, modified).await,
            Disk::Ftp(f) => f.stamp(path, mode, modified).await,
        }
    }
}

pub enum Reader {
    Here(tokio::fs::File),
    Sftp(Box<russh_sftp::client::fs::File>),
    Shell(Box<Pull>),
    Ftp(Box<Fetch>),
}

impl Reader {
    /// When the file was last changed, if the server said so again just now.
    pub fn dated(&self) -> Option<u32> {
        if let Reader::Ftp(f) = self { f.dated } else { None }
    }

    /// Zero at the end. A file that was cut short is an error, not an end.
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Reader::Here(f) => f.read(buf).await,
            Reader::Sftp(f) => f.read(buf).await,
            Reader::Shell(p) => p.read(buf).await,
            Reader::Ftp(f) => f.read(buf).await,
        }
    }
}

pub enum Writer {
    Here(tokio::fs::File),
    Sftp(Box<russh_sftp::client::fs::File>),
    Shell(Box<Push>),
    Ftp(Box<Store>),
}

impl Writer {
    pub async fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        match self {
            Writer::Here(f) => f.write_all(buf).await,
            Writer::Sftp(f) => f.write_all(buf).await,
            Writer::Shell(p) => p.write_all(buf).await,
            Writer::Ftp(f) => f.write_all(buf).await,
        }
    }

    /// Only after this has it all arrived.
    pub async fn finish(self) -> io::Result<()> {
        match self {
            Writer::Here(mut f) => f.flush().await,
            Writer::Sftp(f) => f.close().await,
            Writer::Shell(p) => p.finish().await,
            Writer::Ftp(f) => f.finish().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_from_stat() {
        let m = |s: &str| Meta::from_mode(u32::from_str_radix(s, 16).unwrap(), 5, Some(9));
        assert_eq!(m("81a4"), Meta { kind: Kind::File, link: false, size: 5, mode: Some(0o644), modified: Some(9), owner: None });
        assert!(m("41ED").is_real_folder() && m("41ed").mode == Some(0o755));
        assert!(m("a1ff").link && m("a1ff").kind == Kind::Other && m("11a4").kind == Kind::Other);
    }

    #[test]
    fn reasons_are_plain() {
        let said = |s: &str| oops("open it", &io::Error::other(Said(s.into()))).message;
        assert!(said("cat: /root/x: Permission denied").ends_with("did not give permission."));
        assert!(said("sh: write error: No space left on device").contains("disk is full"));
        assert_eq!(said("strange\u{1b}[31m thing\n"), "Could not open it: the server said \u{201c}strange[31m thing\u{201d}.");
        assert_eq!(oops("x", &io::Error::other(Gone)).code, Code::ConnectionLost);
        assert_eq!(oops("x", &SftpError::Timeout.into()).code, Code::Timeout);
    }

    #[tokio::test]
    async fn this_computer_is_a_disk_too() {
        let d = tempfile::tempdir().unwrap();
        let root = here::shown(d.path()).unwrap();
        let at = |n: &str| format!("{root}/{n}");
        let here = Disk::Here;
        here.make_folder(&at("a")).await.unwrap();
        let mut w = here.write(&at("f"), 3).await.unwrap();
        w.write_all(b"abc").await.unwrap();
        w.finish().await.unwrap();
        assert!(here.write(&at("f"), 3).await.is_err(), "a new file never takes the place of another");
        here.stamp(&at("f"), Some(0o777), Some(1_000_000)).await;
        assert_eq!(here.look(&at("f")).await.unwrap().unwrap(), Meta { kind: Kind::File, link: false, size: 3, mode: cfg!(unix).then_some(0o755), modified: Some(1_000_000), owner: None });
        here.stamp(&at("f"), Some(0o400), None).await;
        assert_eq!(here.look(&at("f")).await.unwrap().unwrap().mode, cfg!(unix).then_some(0o600));
        // Making a link takes special rights on Windows.
        #[cfg(unix)]
        for (to, link) in [("a", "to a"), ("nowhere", "lost")] {
            std::os::unix::fs::symlink(at(to), at(link)).unwrap();
        }
        let (mut all, cut) = here.inside(&root, 10).await.unwrap();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let links = [("lost", Kind::Other, true), ("to a", Kind::Folder, true)];
        let expected: Vec<_> = [("a", Kind::Folder, false), ("f", Kind::File, false)].into_iter().chain(links.into_iter().filter(|_| cfg!(unix))).collect();
        assert_eq!(all.iter().map(|(n, m)| (n.as_str(), m.kind, m.link)).collect::<Vec<_>>(), expected);
        assert!(!cut && here.inside(&root, 1).await.unwrap().1);
        assert_eq!(here.look(&at("none")).await.unwrap(), None);
    }
}
