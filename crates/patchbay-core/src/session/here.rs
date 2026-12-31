//! Paths on this computer, written the way servers write theirs.
//!
//! Everything that browses or copies joins and splits paths at slashes. On Windows a local path is
//! therefore `/C:/Users/ada` in here and in the UI, or `/\\nas\media/films` for a shared folder, and
//! `/` lists the drives. Nothing can be mistaken for the other, because no name on Windows has a
//! slash, a backslash or a colon in it. Elsewhere a path is what it is.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{AppError, Result};

/// The path as this system wants it.
#[cfg(not(windows))]
pub fn native(path: &str) -> io::Result<PathBuf> {
    Ok(path.into())
}

/// The path as it is written in here.
#[cfg(not(windows))]
pub fn shown(p: &Path) -> Result<String> {
    p.to_str().map(str::to_owned).ok_or_else(odd)
}

/// What the user typed or a dialog gave back.
#[cfg(not(windows))]
pub fn typed(p: &str) -> String {
    p.into()
}

/// Whether this is the list of drives, and not a folder.
pub fn is_top(path: &str) -> bool {
    cfg!(windows) && path.trim_end_matches('/').is_empty()
}

fn odd() -> AppError {
    AppError::invalid("One of those names is not valid text, so it cannot be used here.")
}

/// What the system hides, besides names that begin with a dot.
#[cfg(not(windows))]
pub fn hidden(_: &str) -> HashSet<String> {
    HashSet::new()
}

#[cfg(not(windows))]
pub fn drives() -> Vec<String> {
    vec![]
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use std::path::{Component, Prefix};

    use super::*;
    use crate::session::disk::Why;

    fn is_drive(s: &str) -> bool {
        matches!(s.as_bytes(), [d, b':'] if d.is_ascii_alphabetic())
    }

    /// `\\server\share`, but not the names Windows keeps for devices.
    fn is_share(s: &str) -> bool {
        let parts: Vec<&str> = s.strip_prefix(r"\\").unwrap_or_default().split('\\').collect();
        matches!(parts[..], [server, share] if !server.is_empty() && !share.is_empty() && server != "?" && server != ".") && !s.contains([':', '?', '*'])
    }

    pub fn native(path: &str) -> io::Result<PathBuf> {
        let mut parts = path.split('/').filter(|p| !p.is_empty());
        let top = parts.next().filter(|t| path.starts_with('/') && (is_drive(t) || is_share(t)));
        let mut out = format!("{}\\", top.ok_or_else(|| io::Error::other(Why("it is not on any drive".into())))?);
        for (i, p) in parts.enumerate() {
            if p.contains(['\\', ':']) {
                return Err(io::Error::other(Why("Windows does not allow that name".into())));
            }
            out.extend((i > 0).then_some('\\'));
            out.push_str(p);
        }
        Ok(out.into())
    }

    pub fn shown(p: &Path) -> Result<String> {
        let mut out = String::new();
        for c in p.components() {
            let part = match c {
                Component::Prefix(x) => match x.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", char::from(d).to_ascii_uppercase()),
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(r"\\{}\{}", server.to_str().ok_or_else(odd)?, share.to_str().ok_or_else(odd)?),
                    _ => return Err(odd()),
                },
                Component::Normal(n) if !out.is_empty() => n.to_str().ok_or_else(odd)?.into(),
                Component::ParentDir if !out.is_empty() => "..".into(),
                Component::RootDir | Component::CurDir if !out.is_empty() => continue,
                _ => return Err(AppError::invalid("That is not a full path.")),
            };
            out.push('/');
            out.push_str(&part);
        }
        if out.is_empty() { Err(AppError::invalid("That is not a full path.")) } else { Ok(out) }
    }

    /// Also takes the three folders everyone has by name, because they can be moved, and often are.
    pub fn typed(p: &str) -> String {
        let known = match p {
            "Desktop" => dirs::desktop_dir(),
            "Documents" => dirs::document_dir(),
            "Downloads" => dirs::download_dir(),
            _ => None,
        };
        // A path that is in our own way of writing begins with a slash, and so has no drive.
        known.as_deref().or(Some(Path::new(p))).and_then(|p| shown(p).ok()).unwrap_or_else(|| p.into())
    }

    pub fn hidden(dir: &str) -> HashSet<String> {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
        let all = native(dir).and_then(std::fs::read_dir).into_iter().flatten().flatten();
        // Both come with the list, so this does not look at each file again.
        all.filter(|e| e.metadata().is_ok_and(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0)).map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }

    /// The drives there are, as `C:`.
    pub fn drives() -> Vec<String> {
        // SAFETY: takes nothing and only returns a number.
        let bits = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        (0..26u8).filter(|d| bits >> d & 1 == 1).map(|d| format!("{}:", char::from(b'A' + d))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn a_path_is_what_it_is() {
        assert_eq!(native("/a/b c").unwrap(), Path::new("/a/b c"));
        assert_eq!((shown(Path::new("/a/b")).unwrap(), typed("x")), ("/a/b".into(), "x".into()));
        assert!(!is_top("/"));
    }

    #[cfg(windows)]
    #[test]
    fn paths_go_there_and_back() {
        for (theirs, ours) in [(r"C:\", "/C:"), (r"C:\Users\Ada B", "/C:/Users/Ada B"), (r"\\nas\media\films", r"/\\nas\media/films")] {
            assert_eq!(native(ours).unwrap().to_str(), Some(theirs));
            assert_eq!(shown(Path::new(theirs)).unwrap(), ours);
            assert_eq!(typed(ours), ours, "ours is left alone");
        }
        assert_eq!(native("/C:/").unwrap().to_str(), Some(r"C:\"));
        assert_eq!(typed(r"c:\Users/ada\"), "/C:/Users/ada");
        assert_eq!(typed(r"\\?\C:\x"), "/C:/x");
        assert_eq!(typed(r"\\?\UNC\nas\media\x"), r"/\\nas\media/x");
        assert!(typed("Downloads").starts_with("/C:/"));
        // Neither a folder of the drive this app started on, nor a device, nor a second stream of a file.
        for bad in ["/", "/Users", "C:/x", "", r"/\\.\PhysicalDrive0", r"/\\?\C:/x", r"/\\nas/x", "/C:/a:b", r"/C:/a\b", "/C:/x/D:"] {
            assert!(native(bad).is_err(), "{bad}");
        }
        assert!(shown(Path::new(r"\Users")).is_err() && shown(Path::new("x")).is_err() && shown(Path::new(r"\\.\COM1")).is_err());
        assert!(is_top("/") && !is_top("/C:") && drives().contains(&"C:".to_string()));
    }
}
