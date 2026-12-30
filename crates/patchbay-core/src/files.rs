//! Small file helpers: private permissions, atomic replacement, no silent overwrites.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)
}

/// Windows has no mode bits. There, a mode without rights for others becomes an access list that
/// keeps other accounts out, and any other mode leaves what the file got from its folder.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        if is_private(mode) { crate::acl::make_private(path) } else { Ok(()) }
    }
}

/// Who may open a file, as mode bits. On Windows, 0600 or 0644 for whichever is closer.
pub fn mode(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777)
    }
    #[cfg(windows)]
    {
        crate::acl::is_private(path).ok().map(|private| if private { 0o600 } else { 0o644 })
    }
}

/// True if the mode gives other accounts nothing.
pub fn is_private(mode: u32) -> bool {
    mode & 0o077 == 0
}

/// Compares paths the way the system does: Windows ignores case and accepts both slashes.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// The same for every spelling of a path, for use in sets.
pub fn path_key(p: &Path) -> PathBuf {
    if cfg!(windows) { native(p).to_string_lossy().to_lowercase().into() } else { p.to_path_buf() }
}

/// The path with the separators this system uses.
pub fn native(p: &Path) -> PathBuf {
    if cfg!(windows) { p.components().collect() } else { p.to_path_buf() }
}

fn open_new(path: &Path, mode: u32) -> io::Result<File> {
    #[cfg(windows)]
    if is_private(mode) {
        return crate::acl::create_private(path);
    }
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(mode);
    }
    o.open(path)
}

/// Creates a file that must not exist yet, with its final permissions from the first byte.
pub fn write_new(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let mut f = open_new(path, mode)?;
    let done = f.write_all(data).and_then(|()| f.sync_all());
    // Windows cannot remove a file that is still open.
    drop(f);
    if done.is_err() {
        // Only ever removes the half-written file this call created.
        let _ = fs::remove_file(path);
    }
    done
}

/// Replaces a file in one step, so a crash leaves either the old or the new version.
pub fn replace(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    // Follow a symlink (dotfile managers use them) instead of replacing it with a file.
    let target: PathBuf = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    write_new(&tmp, data, mode)?;
    rename(&tmp, &target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// On Windows a virus scanner or search indexer may hold the old file open for a moment, which
/// makes replacing it fail. Trying again shortly afterwards works.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 10 } else { 1 };
    loop {
        tries -= 1;
        match fs::rename(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries > 0 => std::thread::sleep(std::time::Duration::from_millis(20)),
            done => return done,
        }
    }
}

/// Reads a text file if it is a regular file of a sensible size.
pub fn read_small(path: &Path, max: u64) -> io::Result<zeroize::Zeroizing<String>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is not a regular file"));
    }
    if meta.len() > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "it is too large to be a key"));
    }
    fs::read_to_string(path).map(zeroize::Zeroizing::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_keeps_private_files_private() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        for text in ["one", "two"] {
            replace(&p, text.as_bytes(), 0o600).unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), text);
            assert_eq!(mode(&p), Some(0o600));
        }
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "nothing is left behind");
        assert_eq!(write_new(&p, b"three", 0o600).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn paths_match_as_the_system_matches_them() {
        assert!(same_path(Path::new("/a/b"), Path::new("/a/b")));
        assert_eq!(same_path(Path::new(r"C:\Users\Me\.ssh\k"), Path::new("c:/users/me/.ssh/K")), cfg!(windows));
    }
}
