//! Putting a public key on a server, and taking an old one off.
//!
//! The key is sent as input, never as part of a command. The scripts are single lines without
//! single quotes, because the account's own shell reads them first and may not be a POSIX one.

use std::time::Duration;

use super::connect::Connection;
use crate::error::{AppError, Code, Result};

const LIMIT: Duration = Duration::from_secs(20);

/// Adds the line unless that key is already there. Works like ssh-copy-id.
const ADD: &str = r#"sh -c 'umask 077; IFS= read -r line || exit 3; set -f; set -- $line; [ -n "$2" ] || exit 3; d="$HOME/.ssh"; f="$d/authorized_keys"; mkdir -p "$d" || exit 4; if [ -f "$f" ] && grep -qF -e "$2" "$f"; then echo present; exit 0; fi; if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then echo >> "$f" || exit 4; fi; printf "%s\n" "$line" >> "$f" || exit 4; chmod go-w "$HOME" "$d" "$f" 2>/dev/null; command -v restorecon >/dev/null 2>&1 && restorecon -F "$d" "$f" >/dev/null 2>&1; grep -qF -e "$2" "$f" && echo added'"#;

/// Drops every line holding the first key, but only while the second one is in the file. The new
/// file takes the old one's place in one step, so nobody is ever locked out by half a file. A
/// linked file is written through instead, so that it stays linked.
const DROP: &str = r#"sh -c 'umask 077; IFS= read -r old || exit 3; IFS= read -r new || exit 3; [ -n "$old" ] && [ -n "$new" ] || exit 3; f="$HOME/.ssh/authorized_keys"; n=$(grep -cF -e "$old" "$f") || { echo 0; exit 0; }; t=$(mktemp "$HOME/.ssh/patchbay.XXXXXX") || exit 4; r=0; cp -p "$f" "$t" || { rm -f "$t"; exit 4; }; grep -vF -e "$old" "$f" > "$t"; if [ $? -gt 1 ]; then r=4; elif grep -qF -e "$new" "$t"; then if [ -L "$f" ]; then cat "$t" > "$f"; else mv -f "$t" "$f"; fi && echo "$n" || r=4; else r=5; fi; rm -f "$t"; exit $r'"#;

fn no(status: Option<u32>, said: String) -> AppError {
    let e = AppError::new(Code::Io, match status {
        Some(4) => "The server would not let the key file be changed.",
        Some(5) => "The new key is not in the server\u{2019}s key file, so the old one was left alone.",
        _ => "The key could not be changed on this server.",
    });
    e.hint(if said.is_empty() { "This works on servers with an ordinary shell and an authorized_keys file.".into() } else { format!("The server said: {said}") })
}

/// `line` is a public key as in a .pub file. Returns false if the server already had it.
pub async fn add(conn: &Connection, line: &str) -> Result<bool> {
    let line = line.trim();
    if line.contains(['\n', '\r', '\0']) || line.contains("PRIVATE") {
        return Err(AppError::invalid("That is not a public key."));
    }
    let out = conn.exec(ADD, format!("{line}\n").as_bytes(), LIMIT).await?;
    match (out.ok(), out.text().trim()) {
        (true, "added") => Ok(true),
        (true, "present") => Ok(false),
        _ => Err(no(out.status, out.complaint())),
    }
}

/// Takes `old` off the server, given that `new` is there. Returns how many lines went.
pub async fn remove(conn: &Connection, old: &str, new: &str) -> Result<usize> {
    let body = |line: &str| line.split_whitespace().nth(1).map(str::to_owned).ok_or_else(|| AppError::invalid("That is not a public key."));
    let (old, new) = (body(old)?, body(new)?);
    if old == new {
        return Err(AppError::invalid("The old and the new key are the same."));
    }
    let out = conn.exec(DROP, format!("{old}\n{new}\n").as_bytes(), LIMIT).await?;
    match (out.ok(), out.text().trim().parse()) {
        (true, Ok(n)) => Ok(n),
        _ => Err(no(out.status, out.complaint())),
    }
}

// What runs on the server is tried in this computer's own shell, which Windows does not have.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn run(home: &std::path::Path, script: &str, input: &str) -> (Option<i32>, String) {
        let mut c = Command::new("/bin/sh").args(["-c", script]).env("HOME", home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        (o.status.code(), String::from_utf8(o.stdout).unwrap().trim().into())
    }

    #[test]
    fn scripts_change_only_what_they_should() {
        for s in [ADD, DROP] {
            assert_eq!(s.matches('\'').count(), 2);
            assert!(!s.contains(['\n', '!']), "some shells treat these specially");
        }
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".ssh/authorized_keys");
        let read = || std::fs::read_to_string(&f).unwrap();
        assert_eq!(run(d.path(), ADD, "ssh-ed25519 AAAAone me@here * $(id)\n"), (Some(0), "added".into()));
        assert_eq!(read(), "ssh-ed25519 AAAAone me@here * $(id)\n");
        assert_eq!(run(d.path(), ADD, "ssh-ed25519 AAAAone other name\n"), (Some(0), "present".into()));
        // A file whose last line was never finished.
        std::fs::write(&f, "# mine\nfrom=\"10.*\" ssh-rsa AAAAold x").unwrap();
        assert_eq!(run(d.path(), ADD, "ssh-ed25519 AAAAtwo b\n").1, "added");
        assert_eq!(read(), "# mine\nfrom=\"10.*\" ssh-rsa AAAAold x\nssh-ed25519 AAAAtwo b\n");
        assert_eq!(run(d.path(), ADD, "\n").0, Some(3));
        // The old key stays unless the new one is there.
        assert_eq!(run(d.path(), DROP, "AAAAold\nAAAAnone\n").0, Some(5));
        assert!(read().contains("AAAAold"));
        assert_eq!(run(d.path(), DROP, "AAAAold\nAAAAtwo\n"), (Some(0), "1".into()));
        assert_eq!(read(), "# mine\nssh-ed25519 AAAAtwo b\n");
        assert_eq!(run(d.path(), DROP, "AAAAold\nAAAAtwo\n"), (Some(0), "0".into()));
        assert_eq!(run(d.path(), DROP, "\n\n").0, Some(3));
        assert_eq!(std::fs::read_dir(d.path().join(".ssh")).unwrap().count(), 1, "nothing is left behind");
        // The mode stays, and so does a link to a file kept elsewhere.
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        std::fs::write(&f, "a AAAAold\na AAAAtwo\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(run(d.path(), DROP, "AAAAold\nAAAAtwo\n").1, "1");
        assert_eq!((read().as_str(), mode(&f)), ("a AAAAtwo\n", 0o644));
        let real = d.path().join("kept-elsewhere");
        std::fs::write(&real, "a AAAAold\na AAAAtwo\n").unwrap();
        std::fs::remove_file(&f).unwrap();
        std::os::unix::fs::symlink(&real, &f).unwrap();
        assert_eq!(run(d.path(), DROP, "AAAAold\nAAAAtwo\n").1, "1");
        assert!(f.symlink_metadata().unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "a AAAAtwo\n");
    }
}
