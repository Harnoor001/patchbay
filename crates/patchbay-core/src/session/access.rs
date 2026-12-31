//! Whose keys open an account on a server, and taking one of them away.
//!
//! The scripts are single lines without single quotes, for the reason given in `install`. What they
//! need is sent as input. The list is the account's own `authorized_keys`, which is what sshd reads
//! unless its administrator says otherwise. If so, that is reported rather than guessed at.

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use russh::keys::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::connect::Connection;
use crate::error::{AppError, Code, Result};
use crate::keys;
use crate::model::now_ms;
use crate::validate::printable;

const LIMIT: Duration = Duration::from_secs(25);
const DAY: i64 = 86_400_000;

/// Prints the key files, what sshd is told about them, and who signed in lately. Each part starts
/// with a word that was made up for this request, so nothing in a file can pass for a heading.
const LIST: &str = r#"sh -c 'IFS= read -r m || exit 3; for n in authorized_keys authorized_keys2; do f="$HOME/.ssh/$n"; [ -e "$f" ] || continue; if [ -r "$f" ]; then echo "$m keys"; head -c 600000 "$f"; echo; else echo "$m closed"; fi; done; echo "$m rules"; grep -hiE "^[[:space:]]*(AuthorizedKeysFile|AuthorizedKeysCommand|TrustedUserCAKeys)[[:space:]=]" /etc/ssh/sshd_config /etc/ssh/sshd_config.d/*.conf 2>/dev/null; echo "$m log"; w="Accepted publickey for $(id -un) "; cat /var/log/auth.log.1 /var/log/auth.log /var/log/secure 2>/dev/null | grep -aF "$w" | tail -n 4000; t=$(command -v timeout) && t="$t 8"; command -v journalctl >/dev/null 2>&1 && $t journalctl -q --no-pager -o short-unix --since "180 days ago" -t sshd -t sshd-session 2>/dev/null | grep -aF "$w" | tail -n 4000; exit 0'"#;

/// Drops every line that holds the first key. The second one is the key in use: unless it is "-",
/// it has to be there and stays. Each file is replaced in one step, or written through a link.
const TAKE: &str = r#"sh -c 'umask 077; IFS= read -r old || exit 3; IFS= read -r keep || exit 3; [ -n "$old" ] && [ -n "$keep" ] && [ "$old" != "$keep" ] || exit 3; a="$HOME/.ssh/authorized_keys"; b="$a"2; [ "$keep" = - ] || grep -qF -e "$keep" "$a" "$b" 2>/dev/null || exit 5; all=0; for f in "$a" "$b"; do n=$(grep -cF -e "$old" "$f" 2>/dev/null) || continue; t=$(mktemp "$HOME/.ssh/patchbay.XXXXXX") || exit 4; cp -p "$f" "$t" || { rm -f "$t"; exit 4; }; grep -vF -e "$old" "$f" > "$t"; if [ $? -gt 1 ]; then rm -f "$t"; exit 4; fi; if [ -L "$f" ]; then cat "$t" > "$f"; else mv -f "$t" "$f"; fi || { rm -f "$t"; exit 4; }; rm -f "$t"; all=$((all+n)); done; echo "$all"'"#;

/// Puts a line back the way it was, unless it is there.
const GIVE: &str = r#"sh -c 'umask 077; IFS= read -r line || exit 3; [ -n "$line" ] || exit 3; d="$HOME/.ssh"; f="$d/authorized_keys"; mkdir -p "$d" || exit 4; if [ -f "$f" ] && grep -qxF -e "$line" "$f"; then echo present; exit 0; fi; if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then echo >> "$f" || exit 4; fi; printf "%s\n" "$line" >> "$f" || exit 4; echo added'"#;

/// The keys that open one account on one server, as they were when someone looked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Access {
    pub host_id: String,
    pub profile_id: String,
    pub checked_at: i64,
    pub keys: Vec<Holder>,
    /// The fingerprint of the key that was used to look.
    pub used: Option<String>,
    /// Other places where the server looks for keys, in the words of its settings.
    pub elsewhere: Vec<String>,
    /// How far back the server's log goes, if this account may read it.
    pub log_since: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Holder {
    pub fingerprint: String,
    pub algorithm: String,
    pub bits: Option<u32>,
    /// Usually the name of a person and a computer. Whoever added the key wrote it.
    pub comment: String,
    /// Limits such as `from="10.0.0.*"` or `command="…"`, as written there.
    pub limits: String,
    /// Not a key that signs in, but an authority: every certificate it has signed does.
    pub authority: bool,
    pub last_used: Option<i64>,
    pub last_from: Option<String>,
    /// The whole line, to put it back.
    pub line: String,
}

/// Splits at spaces, but not at those inside double quotes.
fn words(line: &str) -> Vec<&str> {
    let (mut out, mut start, mut quoted, mut escaped) = (vec![], None, false, false);
    for (i, c) in line.char_indices() {
        if c.is_whitespace() && !quoted {
            if let Some(s) = start.take() {
                out.push(&line[s..i]);
            }
            continue;
        }
        start.get_or_insert(i);
        if c == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = c == '\\' && !escaped;
    }
    out.extend(start.map(|s| &line[s..]));
    out
}

/// The type and the bytes of a key, if these two words are one.
fn key_of(kind: &str, body: &str) -> Option<Vec<u8>> {
    let bytes = STANDARD.decode(body).or_else(|_| STANDARD_NO_PAD.decode(body)).ok()?;
    let n = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    (bytes.get(4..4usize.checked_add(n)?)? == kind.as_bytes()).then_some(bytes)
}

fn holder(line: &str) -> Option<Holder> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let w = words(line);
    let at = (0..w.len().min(2)).find(|&i| w.get(i + 1).is_some_and(|b| key_of(w[i], b).is_some()))?;
    let bytes = key_of(w[at], w[at + 1])?;
    let limits = if at == 1 { w[0] } else { "" };
    let (algorithm, bits) = PublicKey::from_openssh(&format!("{} {}", w[at], w[at + 1])).map_or_else(|_| (printable(w[at], 60), None), |k| keys::describe(&k));
    let comment = line[(w[at + 1].as_ptr() as usize - line.as_ptr() as usize) + w[at + 1].len()..].trim();
    Some(Holder {
        fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&bytes))),
        algorithm,
        bits,
        comment: printable(comment, 200),
        limits: printable(limits, 600),
        authority: limits.split(',').any(|o| o.eq_ignore_ascii_case("cert-authority")),
        last_used: None,
        last_from: None,
        line: line.into(),
    })
}

/// Days since 1970 of a date, counting years from March so that the leap day comes last.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let era = y.div_euclid(400);
    let (yoe, doy) = (y - era * 400, (153 * m + 2) / 5 + d - 1);
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// When a line in a log was written: seconds since 1970, a full date, or `Dec 30 21:40:26`, which
/// leaves out the year. Good enough to say on which day.
fn time_of(line: &str, now: i64) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let clock = |s: &str| {
        let mut p = s.splitn(3, ':').map(|x| x.get(..2).and_then(|x| x.parse::<i64>().ok()));
        Some((p.next()?? * 3600 + p.next()?? * 60 + p.next()??) * 1000)
    };
    let mut w = line.split_whitespace();
    let first = w.next()?;
    if let Some((secs, _)) = first.split_once('.').filter(|(s, _)| s.len() >= 9 && s.bytes().all(|b| b.is_ascii_digit())) {
        return secs.parse::<i64>().ok()?.checked_mul(1000);
    }
    if let Some((date, time)) = first.split_once('T').filter(|(d, _)| d.len() == 10) {
        let mut p = date.split('-').map(|x| x.parse::<i64>().ok());
        return Some(days(p.next()??, p.next()??, p.next()??) * DAY + clock(time)?);
    }
    let month = MONTHS.find(first).filter(|i| first.len() == 3 && i % 3 == 0)? as i64 / 3 + 1;
    let (day, time) = (w.next()?.parse::<i64>().ok()?, clock(w.next()?)?);
    let year = 1970 + (now as f64 / (365.2425 * DAY as f64)) as i64;
    let at = |y| days(y, month, day) * DAY + time;
    // One day of grace, because the server's clock may be in another time zone.
    Some(if at(year) > now + DAY { at(year - 1) } else { at(year) })
}

fn parse(text: &str, mark: &str, now: i64) -> Result<Access> {
    let mut a = Access { checked_at: now, ..Default::default() };
    let mut part = "";
    let mut seen: HashMap<String, (i64, String)> = HashMap::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix(mark) {
            part = match p.trim() {
                "closed" => return Err(AppError::new(Code::Io, "The list of keys on this server cannot be read by this account.")),
                p => p,
            };
            continue;
        }
        match part {
            "keys" => {
                if let Some(h) = holder(line).filter(|h| !a.keys.iter().any(|x| x.fingerprint == h.fingerprint && x.line == h.line)) {
                    a.keys.push(h);
                }
            }
            "rules" => {
                let rule = printable(&line.split_whitespace().collect::<Vec<_>>().join(" "), 200);
                // What sshd does anyway is not worth a word.
                let rest: Vec<&str> = rule.split(' ').skip(1).filter(|f| !matches!(f.trim_start_matches("%h/").trim_start_matches("./"), ".ssh/authorized_keys" | ".ssh/authorized_keys2" | "none")).collect();
                if !rest.is_empty() && !a.elsewhere.contains(&rule) {
                    a.elsewhere.push(rule);
                }
            }
            "log" => {
                let Some(t) = time_of(line, now) else { continue };
                a.log_since = Some(a.log_since.map_or(t, |s| s.min(t)));
                let after = |word: &str| line.split_whitespace().skip_while(|w| *w != word).nth(1);
                let Some(print) = line.split_whitespace().find(|w| w.starts_with("SHA256:")) else { continue };
                let from = after("from").map(|f| printable(f, 60)).unwrap_or_default();
                if seen.get(print).is_none_or(|(s, _)| *s <= t) {
                    seen.insert(print.into(), (t, from));
                }
            }
            _ => {}
        }
    }
    for k in &mut a.keys {
        if let Some((t, from)) = seen.get(&k.fingerprint) {
            (k.last_used, k.last_from) = (Some(*t), Some(from.clone()).filter(|f| !f.is_empty()));
        }
    }
    Ok(a)
}

pub async fn list(conn: &Connection) -> Result<Access> {
    let mark = uuid::Uuid::new_v4().to_string();
    let out = conn.exec(LIST, format!("{mark}\n").as_bytes(), LIMIT).await?;
    if !out.ok() || !out.text().contains(&mark) {
        return Err(AppError::new(Code::Io, "The keys on this server could not be read.").hint("This works on servers with an ordinary shell and an authorized_keys file."));
    }
    let mut a = parse(&out.text(), &mark, now_ms())?;
    a.used = conn.info.key_fingerprint.clone();
    Ok(a)
}

fn body(line: &str) -> Option<&str> {
    let w = words(line);
    (0..2).find_map(|i| w.get(i + 1).filter(|b| key_of(w[i], b).is_some()).copied())
}

fn no(status: Option<u32>, said: String) -> AppError {
    let e = AppError::new(Code::Io, match status {
        Some(5) => "The key you are signed in with is not in the server\u{2019}s key file any more, so nothing was changed.",
        _ => "The server would not let the key file be changed.",
    });
    if said.is_empty() { e } else { e.hint(format!("The server said: {said}")) }
}

/// Takes a key off the server. The one that signed in stays, whatever is asked.
pub async fn take(conn: &Connection, now: &Access, fingerprint: &str) -> Result<()> {
    let k = now.keys.iter().find(|k| k.fingerprint == fingerprint).ok_or_else(|| AppError::new(Code::NotFound, "That key is no longer on the server."))?;
    if now.used.as_deref() == Some(fingerprint) {
        return Err(AppError::invalid("You are signed in with this key, so it stays.").hint("Put another key on the server first. Then this one can be removed."));
    }
    if k.authority && conn.info.signed_in_with.contains("certificate") {
        return Err(AppError::invalid("You are signed in with a certificate from this authority, so it stays."));
    }
    let used = now.used.as_ref().and_then(|u| now.keys.iter().find(|k| k.fingerprint == *u)).and_then(|k| body(&k.line));
    let old = body(&k.line).ok_or_else(|| AppError::invalid("That is not a public key."))?;
    let out = conn.exec(TAKE, format!("{old}\n{}\n", used.unwrap_or("-")).as_bytes(), LIMIT).await?;
    match (out.ok(), out.text().trim().parse::<usize>()) {
        (true, Ok(n)) if n > 0 => Ok(()),
        _ => Err(no(out.status, out.complaint())),
    }
}

/// Puts a line back that `take` removed.
pub async fn give(conn: &Connection, line: &str) -> Result<()> {
    if line.contains(['\n', '\r', '\0']) || holder(line).is_none() {
        return Err(AppError::invalid("That is not a public key."));
    }
    let out = conn.exec(GIVE, format!("{}\n", line.trim()).as_bytes(), LIMIT).await?;
    if out.ok() { Ok(()) } else { Err(no(out.status, out.complaint())) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::{io::Write, process::{Command, Stdio}};

    const ED: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

    #[cfg(unix)]
    fn run(home: &std::path::Path, script: &str, input: &str) -> (Option<i32>, String) {
        let mut c = Command::new("/bin/sh").args(["-c", script]).env("HOME", home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        (o.status.code(), String::from_utf8(o.stdout).unwrap().trim().into())
    }

    #[test]
    fn lines_are_read_as_sshd_reads_them() {
        let h = holder(&format!("{ED} kavya@laptop at home")).unwrap();
        assert_eq!((h.algorithm.as_str(), h.comment.as_str(), h.limits.as_str(), h.authority), ("Ed25519", "kavya@laptop at home", "", false));
        assert_eq!(h.fingerprint, PublicKey::from_openssh(ED).unwrap().fingerprint(Default::default()).to_string());
        let h = holder(&format!(r#"from="10.0.0.*",command="echo \"a b\"" {ED}"#)).unwrap();
        assert_eq!((h.limits.as_str(), h.comment.as_str()), (r#"from="10.0.0.*",command="echo \"a b\"""#, ""));
        assert!(holder(&format!("cert-authority {ED} lab")).unwrap().authority);
        for not in ["", "# ssh-ed25519 AAAA x", "ssh-ed25519", "ssh-ed25519 AAAA", "hello world again", &format!("ssh-rsa {}", &ED[12..])] {
            assert!(holder(not).is_none(), "{not}");
        }
        assert_eq!(body(&format!(r#"command="x y" {ED} me"#)), Some(&ED[12..]));
    }

    #[test]
    fn times_in_logs() {
        let now = days(2027, 1, 5) * DAY;
        let day = |s: &str| time_of(s, now).map(|t| t.div_euclid(DAY));
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 2, 29) + 1, days(2000, 3, 1));
        assert_eq!(day("2026-12-03T10:11:12.123+00:00 box sshd[1]: x"), Some(days(2026, 12, 3)));
        assert_eq!(day("Dec  3 10:11:12 box sshd[1]: x"), Some(days(2026, 12, 3)), "last year");
        assert_eq!(day("Jan  2 10:11:12 box sshd[1]: x"), Some(days(2027, 1, 2)));
        assert_eq!(time_of("1735600000.123456 box sshd[1]: x", now), Some(1_735_600_000_000));
        for odd in ["", "x", "Foo 1 2:3:4", "Dec x 10:11:12", "2026-xx-03T1", "\u{e9}\u{e9}\u{e9} 1 1"] {
            assert_eq!(time_of(odd, now), None, "{odd}");
        }
    }

    #[test]
    fn the_answer_is_put_together() {
        let print = holder(ED).unwrap().fingerprint;
        let now = days(2026, 12, 31) * DAY;
        let text = format!(
            "M keys\n{ED} me\n\n{ED} me\nM rules\nAuthorizedKeysFile  .ssh/authorized_keys %h/.ssh/authorized_keys2\nTrustedUserCAKeys none\nAuthorizedKeysFile /etc/ssh/keys/%u\nM log\n\
             2026-10-01T00:00:00+00:00 b sshd[1]: Accepted publickey for t from 10.0.0.9 port 1 ssh2: RSA SHA256:other\n\
             2026-12-03T10:00:00+00:00 b sshd[1]: Accepted publickey for t from 10.0.0.4 port 1 ssh2: ED25519 {print}\n\
             2026-11-03T10:00:00+00:00 b sshd[1]: Accepted publickey for t from 10.0.0.5 port 1 ssh2: ED25519 {print}\n"
        );
        let a = parse(&text, "M", now).unwrap();
        assert_eq!((a.keys.len(), a.elsewhere.len()), (1, 1), "{a:?}");
        assert_eq!(a.elsewhere[0], "AuthorizedKeysFile /etc/ssh/keys/%u");
        assert_eq!((a.keys[0].last_from.as_deref(), a.keys[0].last_used.unwrap().div_euclid(DAY)), (Some("10.0.0.4"), days(2026, 12, 3)));
        assert_eq!(a.log_since, Some(days(2026, 10, 1) * DAY));
        assert!(parse("M closed\n", "M", now).is_err());
    }

    // What runs on the server is tried in this computer's own shell, which Windows does not have.
    #[cfg(unix)]
    #[test]
    fn scripts_change_only_what_they_should() {
        for s in [LIST, TAKE, GIVE] {
            assert_eq!(s.matches('\'').count(), 2);
            assert!(!s.contains('\n'));
        }
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join(".ssh/authorized_keys"), d.path().join(".ssh/authorized_keys2"));
        std::fs::create_dir(d.path().join(".ssh")).unwrap();
        let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
        std::fs::write(&a, "# mine\nx AAAAold a\nx AAAAme b\n").unwrap();
        std::fs::write(&b, "from=\"1.*\" x AAAAold c\nx AAAAthird d").unwrap();
        // Not while the key in use is missing, and never that key itself.
        assert_eq!(run(d.path(), TAKE, "AAAAold\nAAAAgone\n").0, Some(5));
        assert_eq!(run(d.path(), TAKE, "AAAAme\nAAAAme\n").0, Some(3));
        assert_eq!(run(d.path(), TAKE, "\n-\n").0, Some(3));
        assert!(read(&a).contains("old"));
        assert_eq!(run(d.path(), TAKE, "AAAAold\nAAAAme\n"), (Some(0), "2".into()));
        assert_eq!((read(&a).as_str(), read(&b).as_str()), ("# mine\nx AAAAme b\n", "x AAAAthird d\n"));
        assert_eq!(run(d.path(), TAKE, "AAAAthird\n-\n"), (Some(0), "1".into()));
        assert_eq!(read(&b), "");
        assert_eq!(std::fs::read_dir(d.path().join(".ssh")).unwrap().count(), 2, "nothing is left behind");
        // Back again, just as it was.
        assert_eq!(run(d.path(), GIVE, "from=\"1.*\" x AAAAold $(id) `id`\n"), (Some(0), "added".into()));
        assert_eq!(run(d.path(), GIVE, "from=\"1.*\" x AAAAold $(id) `id`\n"), (Some(0), "present".into()));
        assert_eq!(read(&a), "# mine\nx AAAAme b\nfrom=\"1.*\" x AAAAold $(id) `id`\n");
        let (ok, said) = run(d.path(), LIST, "M\n");
        assert!(ok == Some(0) && said.starts_with("M keys\n# mine\nx AAAAme b\n") && said.contains("\nM rules\n") && said.contains("\nM log"), "{said}");
        // An account that has no keys at all.
        let e = tempfile::tempdir().unwrap();
        assert!(run(e.path(), LIST, "M\n").1.starts_with("M rules"));
        assert_eq!(run(e.path(), GIVE, "x AAAAnew\n"), (Some(0), "added".into()));
    }
}
