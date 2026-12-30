//! Reading and writing `known_hosts` in OpenSSH's format, so Patchbay and `ssh` always agree
//! about which servers are trusted.
//!
//! Supports plain, wildcard, negated and hashed host patterns, `[host]:port` entries, the
//! `@revoked` marker and `@cert-authority` lines, whose keys vouch for servers by certificate.

use std::path::PathBuf;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha1::Sha1;

use crate::error::{AppError, Code, Result};
use crate::files;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownKey {
    pub algorithm: String,
    pub fingerprint: String,
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Trusted,
    /// Never seen this host.
    Unknown,
    /// Known, but only with other kinds of key.
    OtherTypes(Vec<KnownKey>),
    /// Known with a different key of the same kind. Possibly an attack.
    Changed(Vec<KnownKey>),
    Revoked,
}

#[derive(Debug, Clone)]
pub struct KnownHosts {
    pub user_file: PathBuf,
    pub system_files: Vec<PathBuf>,
}

struct Line<'a> {
    marker: Option<&'a str>,
    patterns: &'a str,
    algorithm: &'a str,
    key: Vec<u8>,
    comment: String,
}

/// A key that may vouch for the servers its patterns cover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Authority {
    pub patterns: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    /// In the user's own file, so it can be taken out again.
    pub own: bool,
}

fn parse(line: &str) -> Option<Line<'_>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.split_ascii_whitespace();
    let mut first = parts.next()?;
    let mut marker = None;
    if first.starts_with('@') {
        marker = Some(first);
        first = parts.next()?;
    }
    let algorithm = parts.next()?;
    let key = B64.decode(parts.next()?).ok()?;
    let comment = parts.collect::<Vec<_>>().join(" ");
    Some(Line { marker, patterns: first, algorithm, key, comment })
}

fn lookup_name(host: &str, port: u16) -> String {
    let host = host.to_lowercase();
    if port == 22 { host } else { format!("[{host}]:{port}") }
}

pub(crate) fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn hash_name(salt: &[u8], name: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha1>::new_from_slice(salt).expect("HMAC accepts any key length");
    mac.update(name.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn hashed_match(entry: &str, name: &str) -> bool {
    let mut parts = entry.trim_start_matches("|1|").split('|');
    let (Some(salt), Some(hash)) = (parts.next(), parts.next()) else { return false };
    match (B64.decode(salt), B64.decode(hash)) {
        (Ok(salt), Ok(hash)) => hash_name(&salt, name) == hash,
        _ => false,
    }
}

fn matches(patterns: &str, name: &str) -> bool {
    let mut hit = false;
    for p in patterns.split(',') {
        if p.starts_with("|1|") {
            hit |= hashed_match(p, name);
        } else if let Some(p) = p.strip_prefix('!') {
            if wildcard(&p.to_lowercase(), name) {
                return false;
            }
        } else {
            hit |= wildcard(&p.to_lowercase(), name);
        }
    }
    hit
}

pub fn fingerprint(key: &[u8]) -> String {
    use russh::keys::ssh_key::{HashAlg, PublicKey};
    PublicKey::from_bytes(key).map(|k| k.fingerprint(HashAlg::Sha256).to_string()).unwrap_or_default()
}

impl KnownHosts {
    fn for_each(&self, mut f: impl FnMut(&PathBuf, usize, Line<'_>)) {
        for file in std::iter::once(&self.user_file).chain(&self.system_files) {
            // A missing file is normal. An unreadable one is the same as "not known", which asks.
            let Ok(bytes) = std::fs::read(file) else { continue };
            for (i, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if let Some(l) = parse(line) {
                    f(file, i + 1, l);
                }
            }
        }
    }

    /// `key` is the public key in SSH wire format, `algorithm` its plain type name.
    pub fn check(&self, host: &str, port: u16, algorithm: &str, key: &[u8]) -> Verdict {
        let name = lookup_name(host, port);
        let bare = lookup_name(host, 22);
        let (mut trusted, mut trusted_bare, mut revoked) = (false, false, false);
        let (mut same_type, mut other_types) = (vec![], vec![]);
        self.for_each(|file, line, l| {
            let hit = matches(l.patterns, &name);
            match l.marker {
                Some("@revoked") => {
                    revoked |= l.key == key && (hit || matches(l.patterns, &bare));
                    return;
                }
                Some(_) => return,
                None => {}
            }
            if !hit {
                // Like ssh: a key saved for the host without a port also vouches for it here.
                trusted_bare |= port != 22 && l.key == key && matches(l.patterns, &bare);
                return;
            }
            if l.key == key {
                trusted = true;
                return;
            }
            let known = KnownKey {
                algorithm: l.algorithm.to_string(),
                fingerprint: fingerprint(&l.key),
                file: file.display().to_string(),
                line,
            };
            if l.algorithm == algorithm { same_type.push(known) } else { other_types.push(known) }
        });
        if revoked {
            Verdict::Revoked
        } else if trusted {
            Verdict::Trusted
        } else if !same_type.is_empty() {
            Verdict::Changed(same_type)
        } else if trusted_bare {
            Verdict::Trusted
        } else if !other_types.is_empty() {
            Verdict::OtherTypes(other_types)
        } else {
            Verdict::Unknown
        }
    }

    /// The keys that may vouch for this host. As in ssh, an entry without a port covers every port.
    pub fn authorities_for(&self, host: &str, port: u16) -> Vec<Vec<u8>> {
        let (name, bare) = (lookup_name(host, port), lookup_name(host, 22));
        let mut out = vec![];
        self.for_each(|_, _, l| {
            if l.marker == Some("@cert-authority") && (matches(l.patterns, &name) || matches(l.patterns, &bare)) {
                out.push(l.key);
            }
        });
        out
    }

    /// Whether an `@revoked` line for this host names the key.
    pub fn is_revoked(&self, host: &str, port: u16, key: &[u8]) -> bool {
        self.check(host, port, "", key) == Verdict::Revoked
    }

    pub fn authorities(&self) -> Vec<Authority> {
        let mut out = vec![];
        self.for_each(|file, _, l| {
            if l.marker == Some("@cert-authority") {
                out.push(Authority {
                    patterns: l.patterns.to_string(),
                    algorithm: l.algorithm.to_string(),
                    fingerprint: fingerprint(&l.key),
                    comment: crate::validate::printable(&l.comment, 200),
                    own: *file == self.user_file,
                });
            }
        });
        out
    }

    /// Lets the owner of a public key vouch for the servers these patterns cover.
    pub fn add_authority(&self, patterns: &str, public: &str) -> Result<()> {
        use russh::keys::ssh_key::PublicKey;
        let patterns: Vec<&str> = patterns.split([',', ' ']).filter(|p| !p.is_empty()).collect();
        let plain = |p: &&str| p.chars().all(|c| c.is_ascii_alphanumeric() || ".-_*?!:[]".contains(c));
        if patterns.is_empty() || !patterns.iter().all(plain) || patterns.iter().all(|p| p.starts_with('!')) {
            return Err(AppError::invalid("Enter the server names it may vouch for, such as *.example.com."));
        }
        let public = public.trim().trim_start_matches("@cert-authority").trim();
        let key = PublicKey::from_openssh(public).map_err(|_| AppError::invalid("That is not a public key. It starts with something like ssh-ed25519."))?;
        let wire = key.to_bytes().map_err(|_| AppError::invalid("That public key could not be read."))?;
        let patterns = patterns.join(",").to_lowercase();
        let print = fingerprint(&wire);
        if self.authorities().iter().any(|a| a.fingerprint == print && a.patterns == patterns) {
            return Err(AppError::new(Code::Conflict, "That authority is already trusted for those servers."));
        }
        let mut text = self.read_user_file()?;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let algorithm = public.split_ascii_whitespace().next().unwrap_or_default();
        let comment = crate::validate::printable(&key.comment().to_string(), 200);
        text.push_str(format!("@cert-authority {patterns} {algorithm} {} {comment}", B64.encode(&wire)).trim_end());
        text.push('\n');
        self.save(&text)
    }

    pub fn remove_authority(&self, patterns: &str, print: &str) -> Result<()> {
        let old = self.read_user_file()?;
        let gone = |raw: &str| parse(raw).is_some_and(|l| l.marker == Some("@cert-authority") && l.patterns == patterns && fingerprint(&l.key) == print);
        self.save(&old.split_inclusive('\n').filter(|l| !gone(l)).collect::<String>())
    }

    /// The key types already saved for a host. Asking the server for these first avoids a
    /// needless "unknown key" question when it has several.
    pub fn known_types(&self, host: &str, port: u16) -> Vec<String> {
        let name = lookup_name(host, port);
        let mut out: Vec<String> = vec![];
        self.for_each(|_, _, l| {
            if l.marker.is_none() && matches(l.patterns, &name) && !out.iter().any(|a| a == l.algorithm) {
                out.push(l.algorithm.to_string());
            }
        });
        out
    }

    fn read_user_file(&self) -> Result<String> {
        match std::fs::read(&self.user_file) {
            Ok(b) => String::from_utf8(b).map_err(|_| {
                AppError::new(Code::Io, "known_hosts contains bytes that are not text, so it was left alone.")
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(AppError::io("read known_hosts", &e)),
        }
    }

    fn save(&self, text: &str) -> Result<()> {
        if let Some(dir) = self.user_file.parent() {
            files::create_private_dir(dir).map_err(|e| AppError::io("create the .ssh folder", &e))?;
        }
        let mode = files::mode(&self.user_file).unwrap_or(0o600);
        files::replace(&self.user_file, text.as_bytes(), mode).map_err(|e| AppError::io("save known_hosts", &e))
    }

    fn append(text: &mut String, host: &str, port: u16, algorithm: &str, key: &[u8]) {
        let name = lookup_name(host, port);
        // Keep the file's own style: if its entries are hashed, hash the new one too.
        let hashed = text.lines().filter(|l| l.starts_with("|1|")).count();
        let entries = text.lines().filter(|l| parse(l).is_some()).count();
        let shown = if hashed > 0 && hashed * 2 >= entries {
            let salt: [u8; 20] = {
                let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
                let mut s = [0; 20];
                s[..16].copy_from_slice(a.as_bytes());
                s[16..].copy_from_slice(&b.as_bytes()[..4]);
                s
            };
            format!("|1|{}|{}", B64.encode(salt), B64.encode(hash_name(&salt, &name)))
        } else {
            name
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("{shown} {algorithm} {}\n", B64.encode(key)));
    }

    pub fn trust(&self, host: &str, port: u16, algorithm: &str, key: &[u8]) -> Result<()> {
        let mut text = self.read_user_file()?;
        Self::append(&mut text, host, port, algorithm, key);
        self.save(&text)
    }

    /// Forgets every key saved for this host and trusts the new one. The previous file is kept
    /// as `known_hosts.old`, as `ssh-keygen -R` does.
    pub fn replace(&self, host: &str, port: u16, algorithm: &str, key: &[u8]) -> Result<()> {
        let name = lookup_name(host, port);
        let old = self.read_user_file()?;
        let mut text = String::with_capacity(old.len());
        for raw in old.split_inclusive('\n') {
            let Some(l) = parse(raw).filter(|l| l.marker.is_none() && matches(l.patterns, &name)) else {
                text.push_str(raw);
                continue;
            };
            // Other names on the same line keep their entry.
            let rest: Vec<&str> = l
                .patterns
                .split(',')
                .filter(|p| !(p.eq_ignore_ascii_case(&name) || p.starts_with("|1|") && hashed_match(p, &name)))
                .collect();
            if matches(&rest.join(","), &name) {
                return Err(AppError::new(Code::Io, "A wildcard entry in known_hosts covers this server, so Patchbay did not change it.")
                    .hint(format!("Edit {} by hand if the new key is right.", self.user_file.display())));
            }
            if !rest.is_empty() {
                text.push_str(&raw.replacen(l.patterns, &rest.join(","), 1));
            }
        }
        if !old.is_empty() {
            let backup = self.user_file.with_file_name("known_hosts.old");
            files::replace(&backup, old.as_bytes(), 0o600).map_err(|e| AppError::io("back up known_hosts", &e))?;
        }
        Self::append(&mut text, host, port, algorithm, key);
        self.save(&text)?;
        match self.check(host, port, algorithm, key) {
            Verdict::Trusted => Ok(()),
            _ => {
                let file = self.system_files.first().map(|f| f.display().to_string()).unwrap_or_default();
                Err(AppError::new(Code::Io, "This server's old key is saved in a system file that Patchbay cannot change.")
                    .hint(format!("Ask whoever manages this computer to update {file}.")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Three throwaway public keys made for these tests.
    const A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";
    const ED: &str = "ssh-ed25519";

    fn k(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    fn with(text: &str) -> (tempfile::TempDir, KnownHosts) {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("known_hosts");
        std::fs::write(&f, text).unwrap();
        (d, KnownHosts { user_file: f, system_files: vec![] })
    }

    #[test]
    fn plain_and_ports() {
        let (_d, h) = with(&format!("# note\nBox.example,10.0.0.4 {ED} {A} me\n[other]:2222 {ED} {B}\n"));
        assert_eq!(h.check("box.example", 22, ED, &k(A)), Verdict::Trusted);
        assert_eq!(h.check("10.0.0.4", 22, ED, &k(A)), Verdict::Trusted);
        assert!(matches!(h.check("box.example", 22, ED, &k(B)), Verdict::Changed(v) if v[0].line == 2));
        assert_eq!(h.check("other", 2222, ED, &k(B)), Verdict::Trusted);
        assert_eq!(h.check("other", 22, ED, &k(B)), Verdict::Unknown);
        // Same key saved without the port is accepted, a different one is simply unknown.
        assert_eq!(h.check("box.example", 2200, ED, &k(A)), Verdict::Trusted);
        assert_eq!(h.check("box.example", 2200, ED, &k(B)), Verdict::Unknown);
        assert!(matches!(h.check("box.example", 22, "ssh-rsa", b"x"), Verdict::OtherTypes(_)));
    }

    #[test]
    fn hashed_wildcard_negated_revoked() {
        let salt = [7u8; 20];
        let hashed = format!("|1|{}|{}", B64.encode(salt), B64.encode(hash_name(&salt, "secret.host")));
        let (_d, h) = with(&format!(
            "{hashed} {ED} {A}\n*.lab,!bad.lab {ED} {A}\n@revoked * {ED} {B}\n@cert-authority *.org {ED} {A}\n"
        ));
        assert_eq!(h.check("secret.host", 22, ED, &k(A)), Verdict::Trusted);
        assert_eq!(h.check("gpu.lab", 22, ED, &k(A)), Verdict::Trusted);
        assert_eq!(h.check("bad.lab", 22, ED, &k(A)), Verdict::Unknown);
        assert_eq!(h.check("anything", 22, ED, &k(B)), Verdict::Revoked);
        assert_eq!(h.check("x.org", 22, ED, &k(A)), Verdict::Unknown);
    }

    #[test]
    fn authorities_are_matched_added_and_removed() {
        let (_d, h) = with(&format!("web {ED} {A}\n@cert-authority *.org,!bad.org {ED} {A} the lab\n@revoked * {ED} {B}"));
        assert_eq!(h.authorities_for("x.org", 22), vec![k(A)]);
        assert_eq!(h.authorities_for("x.org", 2222), vec![k(A)]);
        assert!(h.authorities_for("bad.org", 22).is_empty() && h.authorities_for("web", 22).is_empty());
        assert!(h.is_revoked("x.org", 2222, &k(B)) && !h.is_revoked("x.org", 22, &k(A)));
        // An authority is not itself a server's key.
        assert_eq!(h.check("x.org", 22, ED, &k(A)), Verdict::Unknown);
        let before = std::fs::read_to_string(&h.user_file).unwrap();
        h.add_authority("*.Lab.example, gpu?", &format!("{ED} {A} ca@lab\n")).unwrap();
        assert_eq!(std::fs::read_to_string(&h.user_file).unwrap(), format!("{before}\n@cert-authority *.lab.example,gpu? {ED} {A} ca@lab\n"));
        assert_eq!(h.authorities()[1], Authority { patterns: "*.lab.example,gpu?".into(), algorithm: ED.into(), fingerprint: fingerprint(&k(A)), comment: "ca@lab".into(), own: true });
        assert_eq!(h.authorities_for("gpu1", 22), vec![k(A)]);
        assert_eq!(h.add_authority("*.lab.example,gpu?", &format!("{ED} {A}")).unwrap_err().code, Code::Conflict);
        for (patterns, key) in [("", A), ("!x", A), ("a\nb", A), ("a|b", A), ("a", "nonsense")] {
            assert!(h.add_authority(patterns, &format!("{ED} {key}")).is_err(), "{patterns:?}");
        }
        h.remove_authority("*.lab.example,gpu?", &fingerprint(&k(A))).unwrap();
        assert_eq!(std::fs::read_to_string(&h.user_file).unwrap(), format!("{before}\n"));
    }

    #[test]
    fn trust_appends_and_keeps_style() {
        let (_d, h) = with(&format!("a {ED} {A}"));
        h.trust("b", 2222, ED, &k(B)).unwrap();
        let t = std::fs::read_to_string(&h.user_file).unwrap();
        assert_eq!(t, format!("a {ED} {A}\n[b]:2222 {ED} {B}\n"));

        let salt = [1u8; 20];
        let hashed = format!("|1|{}|{}", B64.encode(salt), B64.encode(hash_name(&salt, "a")));
        let (_d, h) = with(&format!("{hashed} {ED} {A}\n"));
        h.trust("b", 22, ED, &k(B)).unwrap();
        let t = std::fs::read_to_string(&h.user_file).unwrap();
        assert!(t.lines().nth(1).unwrap().starts_with("|1|"));
        assert_eq!(h.check("b", 22, ED, &k(B)), Verdict::Trusted);
    }

    #[test]
    fn replace_only_touches_this_host() {
        let (d, h) = with(&format!("a,b {ED} {A}\nc {ED} {A}\n"));
        h.replace("a", 22, ED, &k(B)).unwrap();
        assert_eq!(h.check("a", 22, ED, &k(B)), Verdict::Trusted);
        assert!(matches!(h.check("a", 22, ED, &k(A)), Verdict::Changed(_)));
        assert_eq!(h.check("b", 22, ED, &k(A)), Verdict::Trusted);
        assert_eq!(h.check("c", 22, ED, &k(A)), Verdict::Trusted);
        assert!(d.path().join("known_hosts.old").exists());
    }

    #[test]
    fn replace_refuses_wildcards() {
        let line = format!("*.lab {ED} {A}\n");
        let (_d, h) = with(&line);
        assert!(h.replace("gpu.lab", 22, ED, &k(B)).is_err());
        assert_eq!(std::fs::read_to_string(&h.user_file).unwrap(), line);
    }
}
