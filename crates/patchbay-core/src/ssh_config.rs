//! Reads `~/.ssh/config` the way OpenSSH does: first value wins, `Host` patterns with
//! wildcards and negation, `Include`, and the common `%` tokens. The file is never written.

use std::path::{Path, PathBuf};

use serde::Serialize;
use sha1::{Digest, Sha1};

use crate::files;
use crate::known_hosts::wildcard;
use crate::model::ForwardKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConfigEntry {
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub identity_files: Vec<PathBuf>,
    /// Each hop as written: `[user@]host[:port]` or another alias.
    pub proxy_jump: Vec<String>,
    pub password_only: bool,
    pub connect_timeout_secs: Option<u32>,
    pub keepalive_secs: Option<u32>,
    pub remote_command: Option<String>,
    pub env: Vec<(String, String)>,
    pub proxy_command: Option<String>,
    pub forward_agent: bool,
    pub forward_x11: bool,
    pub forwards: Vec<ConfigForward>,
    /// Settings Patchbay does not carry over, in plain words.
    pub notes: Vec<String>,
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigForward {
    pub kind: ForwardKind,
    pub listen_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

impl ConfigEntry {
    /// Changes when anything that affects the connection changes.
    pub fn signature(&self) -> String {
        let mut s = format!(
            "{:?}",
            (
                &self.hostname, self.port, &self.username, &self.identity_files, &self.proxy_jump,
                self.password_only, self.connect_timeout_secs, self.keepalive_secs, &self.remote_command, &self.env,
            )
        );
        // Added later, and only when used, so entries imported by an older version still match.
        if self.proxy_command.is_some() || self.forward_agent || !self.forwards.is_empty() {
            s += &format!("{:?}", (&self.proxy_command, self.forward_agent, &self.forwards));
        }
        if self.forward_x11 {
            s += "x11";
        }
        Sha1::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }
}

enum Node {
    Host(Vec<String>, PathBuf, usize),
    Match(Vec<String>),
    Set(String, Vec<String>),
    Include(Vec<Node>),
}

/// Splits a line into its keyword and arguments, honouring quotes, `=` and trailing comments.
fn tokens(line: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let (mut cur, mut quoted, mut started) = (String::new(), false, false);
    let mut chars = line.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if matches!(chars.peek(), Some('"' | '\\')) => cur.extend(chars.next()),
            '#' if !quoted && !started => break,
            c if !quoted && (c.is_whitespace() || (c == '=' && out.is_empty())) => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                    // `Port = 22`: swallow the separator after the keyword.
                    if out.len() == 1 && c != '=' {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                        if chars.peek() == Some(&'=') {
                            chars.next();
                        }
                    }
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

pub struct Reader<'a> {
    pub home: &'a Path,
    pub ssh_dir: &'a Path,
    pub local_user: &'a str,
}

impl Reader<'_> {
    fn expand_home(&self, s: &str) -> PathBuf {
        let rest = s.strip_prefix("~/").or_else(|| s.strip_prefix(r"~\").filter(|_| cfg!(windows)));
        files::native(&match rest {
            Some(rest) => self.home.join(rest),
            None if s == "~" => self.home.to_path_buf(),
            None => PathBuf::from(s),
        })
    }

    fn load(&self, file: &Path, depth: u8, problems: &mut Vec<String>) -> Vec<Node> {
        let mut nodes = vec![];
        let text = match std::fs::read(file) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    problems.push(format!("Could not read {}: {e}.", file.display()));
                }
                return nodes;
            }
        };
        for (i, line) in text.lines().enumerate() {
            let mut t = tokens(line);
            if t.is_empty() {
                continue;
            }
            let key = t.remove(0).to_ascii_lowercase();
            match key.as_str() {
                "host" => nodes.push(Node::Host(t, file.to_path_buf(), i + 1)),
                "match" => nodes.push(Node::Match(t)),
                "include" => {
                    if depth >= 16 {
                        problems.push(format!("{} includes too many levels of files.", file.display()));
                        continue;
                    }
                    let mut inner = vec![];
                    for pattern in t {
                        let p = self.expand_home(&pattern);
                        let p = if p.is_absolute() { p } else { self.ssh_dir.join(p) };
                        for f in glob::glob(&p.to_string_lossy()).into_iter().flatten().flatten() {
                            inner.extend(self.load(&f, depth + 1, problems));
                        }
                    }
                    nodes.push(Node::Include(inner));
                }
                // These take the rest of the line exactly as written, quotes and all.
                "proxycommand" | "remotecommand" => {
                    let rest = line.trim()[key.len()..].trim_start();
                    let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
                    nodes.push(Node::Set(key, vec![rest.to_string()]));
                }
                _ => nodes.push(Node::Set(key, t)),
            }
        }
        nodes
    }

    /// Every named host in the file, resolved, in the order written.
    pub fn read(&self, file: &Path) -> (Vec<ConfigEntry>, Vec<String>) {
        let mut problems = vec![];
        let nodes = self.load(file, 0, &mut problems);
        let mut aliases: Vec<(String, PathBuf, usize)> = vec![];
        let mut conditional = false;
        collect(&nodes, &mut aliases, &mut conditional);
        if conditional {
            problems.push("Match blocks in your config are not used. Only Host blocks are imported.".into());
        }
        let entries = aliases.into_iter().map(|(a, f, l)| self.resolve(&nodes, a, f, l)).collect();
        (entries, problems)
    }

    fn resolve(&self, nodes: &[Node], alias: String, file: PathBuf, line: usize) -> ConfigEntry {
        let mut set: Vec<(&str, &[String])> = vec![];
        gather(nodes, &alias, true, &mut set);
        let first = |k: &str| {
            set.iter().find(|(n, v)| *n == k && !v.is_empty()).map(|(_, v)| v[0].as_str())
        };
        let joined = |k: &str| set.iter().find(|(n, v)| *n == k && !v.is_empty()).map(|(_, v)| v.join(" "));
        let no = |k: &str| first(k).is_some_and(|v| v.eq_ignore_ascii_case("no"));
        let number = |k: &str| first(k).and_then(|v| v.parse::<u32>().ok());

        let hostname = first("hostname").map_or(alias.clone(), |h| h.replace("%h", &alias).replace("%%", "%"));
        let username = first("user").unwrap_or(self.local_user).to_string();
        let port = first("port").and_then(|p| p.parse().ok()).filter(|p| *p != 0).unwrap_or(22);
        let mut notes = vec![];

        let mut identity_files = vec![];
        for (_, v) in set.iter().filter(|(n, v)| *n == "identityfile" && !v.is_empty()) {
            if v[0].eq_ignore_ascii_case("none") {
                continue;
            }
            let p = v[0]
                .replace("%d", &self.home.to_string_lossy())
                .replace("%h", &hostname)
                .replace("%r", &username)
                .replace("%u", self.local_user)
                .replace("%p", &port.to_string())
                .replace("%n", &alias)
                .replace("%%", "%");
            let p = self.expand_home(&p);
            if !identity_files.contains(&p) {
                identity_files.push(p);
            }
        }
        if identity_files.len() > 1 {
            notes.push("Several keys are listed. The first one that exists is used.".to_string());
        }

        let proxy_jump = first("proxyjump")
            .filter(|v| !v.eq_ignore_ascii_case("none"))
            .map(|v| v.split(',').map(|s| s.trim().trim_start_matches("ssh://").to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();

        let preferred = first("preferredauthentications").unwrap_or_default().to_ascii_lowercase();
        let password_only = no("pubkeyauthentication")
            || (!preferred.is_empty() && !preferred.split(',').any(|m| m.trim() == "publickey"));

        let env = set
            .iter()
            .filter(|(n, _)| *n == "setenv")
            .flat_map(|(_, v)| v.iter())
            .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();

        // Whichever of the two comes first in the file wins, as in ssh.
        let order = set.iter().find(|(n, v)| (*n == "proxyjump" || *n == "proxycommand") && !v.is_empty()).map(|(n, _)| *n);
        let proxy_command = first("proxycommand")
            .filter(|v| order == Some("proxycommand") && !v.is_empty() && !v.eq_ignore_ascii_case("none"))
            .map(str::to_string);
        let proxy_jump: Vec<String> = if order == Some("proxycommand") { vec![] } else { proxy_jump };

        let mut forwards = vec![];
        for (k, v) in set.iter().filter(|(k, v)| k.ends_with("forward") && !v.is_empty()) {
            let kind = match *k {
                "localforward" => ForwardKind::Local,
                "remoteforward" => ForwardKind::Remote,
                "dynamicforward" => ForwardKind::Dynamic,
                _ => continue,
            };
            match forward(kind, v) {
                Some((f, open)) => {
                    if open {
                        notes.push(format!("Port {} was open to other computers. Patchbay keeps it on this one.", f.listen_port));
                    }
                    if !forwards.contains(&f) {
                        forwards.push(f);
                    }
                }
                None => notes.push(format!("A {k} line is of a kind Patchbay does not support.")),
            }
        }
        let forward_agent = first("forwardagent").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        let forward_x11 = first("forwardx11").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        for (k, label) in [
            ("certificatefile", "CertificateFile"), ("identityagent", "IdentityAgent"),
            ("hostkeyalias", "HostKeyAlias"), ("userknownhostsfile", "UserKnownHostsFile"),
        ] {
            if first(k).is_some() {
                notes.push(format!("{label} is not carried over."));
            }
        }
        if first("stricthostkeychecking").is_some_and(|v| ["no", "off", "accept-new"].contains(&v.to_ascii_lowercase().as_str())) {
            notes.push("Your config relaxes host key checking. Patchbay always checks.".into());
        }

        ConfigEntry {
            alias,
            hostname,
            port,
            username,
            identity_files,
            proxy_jump,
            password_only,
            connect_timeout_secs: number("connecttimeout"),
            keepalive_secs: number("serveraliveinterval"),
            remote_command: joined("remotecommand").filter(|v| !v.eq_ignore_ascii_case("none")),
            env,
            proxy_command,
            forward_agent,
            forward_x11,
            forwards,
            notes,
            file: file.display().to_string(),
            line,
        }
    }
}

fn collect(nodes: &[Node], out: &mut Vec<(String, PathBuf, usize)>, conditional: &mut bool) {
    for n in nodes {
        match n {
            Node::Host(patterns, f, l) => {
                for p in patterns.iter().filter(|p| !p.contains(['*', '?', '!'])) {
                    if !out.iter().any(|(a, ..)| a == p) {
                        out.push((p.clone(), f.clone(), *l));
                    }
                }
            }
            Node::Include(inner) => collect(inner, out, conditional),
            Node::Match(args) => *conditional |= !is_match_all(args),
            Node::Set(..) => {}
        }
    }
}

fn is_match_all(args: &[String]) -> bool {
    args.len() == 1 && args[0].eq_ignore_ascii_case("all")
}

fn gather<'a>(nodes: &'a [Node], alias: &str, outer: bool, out: &mut Vec<(&'a str, &'a [String])>) {
    let mut active = outer;
    for n in nodes {
        match n {
            Node::Host(patterns, ..) => {
                let denied = patterns.iter().filter_map(|p| p.strip_prefix('!')).any(|p| wildcard(p, alias));
                active = outer && !denied && patterns.iter().any(|p| !p.starts_with('!') && wildcard(p, alias));
            }
            Node::Match(args) => active = outer && is_match_all(args),
            Node::Include(inner) if active => gather(inner, alias, true, out),
            Node::Set(k, v) if active => out.push((k, v)),
            _ => {}
        }
    }
}

/// `[bind:]port host:hostport`. Also says whether it was open to other computers.
fn forward(kind: ForwardKind, args: &[String]) -> Option<(ConfigForward, bool)> {
    let (bind, port) = match args[0].rsplit_once(':') {
        Some((b, p)) => (b.trim_matches(['[', ']']), p),
        None => ("", args[0].as_str()),
    };
    let listen_port = port.parse().ok().filter(|p| *p != 0)?;
    let open = !matches!(bind, "" | "localhost" | "127.0.0.1" | "::1");
    let (target_host, target_port) = match (kind, args.get(1)) {
        (ForwardKind::Dynamic, _) => (String::new(), 0),
        (_, Some(t)) => {
            let (h, p) = t.rsplit_once(':')?;
            (h.trim_matches(['[', ']']).to_string(), p.parse().ok().filter(|p| *p != 0)?)
        }
        (_, None) => return None,
    };
    if target_host.starts_with('/') { None } else { Some((ConfigForward { kind, listen_port, target_host, target_port }, open)) }
}

/// `[user@]host[:port]`, with IPv6 in brackets.
pub fn parse_destination(s: &str) -> Option<(Option<String>, String, u16)> {
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) => (Some(u.to_string()).filter(|u| !u.is_empty()), r),
        None => (None, s),
    };
    let (host, port) = if let Some(r) = rest.strip_prefix('[') {
        let (h, tail) = r.split_once(']')?;
        (h, tail.strip_prefix(':'))
    } else if rest.matches(':').count() == 1 {
        let (h, p) = rest.split_once(':')?;
        (h, Some(p))
    } else {
        (rest, None)
    };
    let port = match port {
        Some(p) => p.parse().ok().filter(|p| *p != 0)?,
        None => 22,
    };
    if host.is_empty() { None } else { Some((user, host.to_string(), port)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(files: &[(&str, &str)]) -> (Vec<ConfigEntry>, Vec<String>) {
        let d = tempfile::tempdir().unwrap();
        for (n, t) in files {
            let p = d.path().join(n);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        let r = Reader { home: Path::new("/home/me"), ssh_dir: d.path(), local_user: "me" };
        r.read(&d.path().join("config"))
    }

    #[test]
    fn the_basics() {
        let (e, p) = read(&[("config", r#"
# servers
Host dgx dgx-alt
    HostName 10.1.2.3
    User researcher
    Port = 2222
    IdentityFile "~/.ssh/lab dgx"
    ProxyJump gate,admin@hop.example:2200

Host gate
  hostname gate.example   # trailing comment
  StrictHostKeyChecking no

Host *
    User fallback
    ServerAliveInterval 45
    IdentityFile ~/.ssh/common
"#)]);
        assert!(p.is_empty());
        assert_eq!(e.iter().map(|e| e.alias.as_str()).collect::<Vec<_>>(), ["dgx", "dgx-alt", "gate"]);
        assert_eq!((e[0].hostname.as_str(), e[0].port, e[0].username.as_str()), ("10.1.2.3", 2222, "researcher"));
        assert_eq!(e[0].identity_files, [PathBuf::from("/home/me/.ssh/lab dgx"), PathBuf::from("/home/me/.ssh/common")]);
        assert_eq!(e[0].proxy_jump, ["gate", "admin@hop.example:2200"]);
        assert_eq!(e[0].keepalive_secs, Some(45));
        assert_eq!(e[2].hostname, "gate.example");
        assert_eq!(e[2].username, "fallback");
        assert!(e[2].notes.iter().any(|n| n.contains("always checks")));
    }

    #[test]
    fn first_value_wins_and_negation() {
        let (e, _) = read(&[("config", "Host *.lab !bad.lab\n Port 2200\nHost good.lab bad.lab\n Port 99\nHost x\n HostName %h.example\n")]);
        assert_eq!(e[0].port, 2200);
        assert_eq!(e[1].port, 99);
        assert_eq!(e[2].hostname, "x.example");
        assert_eq!(e[2].username, "me");
    }

    #[test]
    fn includes_and_match() {
        let (e, p) = read(&[
            ("config", "Include conf.d/*\nMatch host foo\n User nope\nMatch all\n Port 7\nHost last\n User z\n"),
            ("conf.d/a", "Host inc\n User a\n"),
            ("conf.d/b", "Host other\n PreferredAuthentications password\n"),
        ]);
        assert_eq!(e.iter().map(|e| e.alias.as_str()).collect::<Vec<_>>(), ["inc", "other", "last"]);
        assert_eq!((e[0].username.as_str(), e[0].port), ("a", 7));
        assert!(e[1].password_only);
        assert_eq!(p.len(), 1);
    }

    #[test]
    #[cfg(windows)]
    fn windows_paths() {
        let d = tempfile::tempdir().unwrap();
        let text = "Host a\r\n  IdentityFile ~\\.ssh\\one\r\nHost b\r\n  IdentityFile \"C:/Users/me/.ssh/two\"\r\nHost c\r\n  IdentityFile C:\\Users\\me\\.ssh\\three\r\n";
        std::fs::write(d.path().join("config"), text).unwrap();
        let r = Reader { home: Path::new(r"C:\Users\me"), ssh_dir: d.path(), local_user: "me" };
        let (e, _) = r.read(&d.path().join("config"));
        let files: Vec<_> = e.iter().map(|e| e.identity_files[0].display().to_string()).collect();
        assert_eq!(files, [r"C:\Users\me\.ssh\one", r"C:\Users\me\.ssh\two", r"C:\Users\me\.ssh\three"]);
    }

    #[test]
    fn include_loop_ends() {
        let (e, p) = read(&[("config", "Include config\nHost a\n")]);
        assert_eq!(e.len(), 1);
        assert!(!p.is_empty());
    }

    #[test]
    fn destinations() {
        assert_eq!(parse_destination("a@b:3"), Some((Some("a".into()), "b".into(), 3)));
        assert_eq!(parse_destination("[::1]:3"), Some((None, "::1".into(), 3)));
        assert_eq!(parse_destination("::1"), Some((None, "::1".into(), 22)));
        assert_eq!(parse_destination("b:x"), None);
    }
}
