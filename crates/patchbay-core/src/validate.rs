//! Input checks. Nothing here is ever passed to a shell, but bad values are still refused
//! early so the user gets a clear message instead of a protocol error.

use crate::error::{AppError, Result};
use crate::model::{Advanced, AuthMethod, Encryption, Forward, ForwardKind, Host, Jump, Profile, Protocol, SavedCommand};

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

pub fn hostname(raw: &str) -> Result<String> {
    let s = raw.trim();
    // Accept the bracketed IPv6 form people paste.
    let s = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(s);
    if s.is_empty() {
        return Err(AppError::invalid("Enter a hostname or IP address."));
    }
    if s.len() > 253 {
        return Err(AppError::invalid("That hostname is too long."));
    }
    if s.contains(':') {
        // Only an IPv6 address may contain a colon. A zone id is allowed after '%'.
        let (addr, zone) = s.split_once('%').map_or((s, None), |(a, z)| (a, Some(z)));
        let zone_ok = zone.is_none_or(|z| {
            !z.is_empty() && z.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        });
        if addr.parse::<std::net::Ipv6Addr>().is_err() || !zone_ok {
            return Err(AppError::invalid("That is not a valid address.")
                .hint("Put the port in its own field."));
        }
        return Ok(s.to_string());
    }
    let ok = s.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !ok || s.starts_with('-') || s.starts_with('.') || s.contains("..") {
        return Err(AppError::invalid("That is not a valid hostname or IP address.")
            .hint("Use letters, digits, dots and hyphens, for example dgx.example.edu."));
    }
    Ok(s.to_string())
}

pub fn username(raw: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(AppError::invalid("Enter the username to sign in with."));
    }
    if s.len() > 128 || has_control(s) || s.chars().any(char::is_whitespace) || s.starts_with('-') {
        return Err(AppError::invalid("That username has characters that cannot be used."));
    }
    Ok(s.to_string())
}

pub fn port(p: u16) -> Result<u16> {
    if p == 0 { Err(AppError::invalid("The port must be between 1 and 65535.")) } else { Ok(p) }
}

pub fn label(raw: &str, what: &str, max: usize) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(AppError::invalid(format!("Give the {what} a name.")));
    }
    if s.chars().count() > max || has_control(s) {
        return Err(AppError::invalid(format!("That {what} name is too long or has odd characters.")));
    }
    Ok(s.to_string())
}

/// Names Windows keeps for devices, whatever their extension. Writing to `nul` loses the key.
pub fn is_device(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or(&lower).trim_end();
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || stem.strip_prefix("com").or(stem.strip_prefix("lpt")).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
}

/// A bare file name for a new key: no folders, no hidden files, nothing that reads as an option.
pub fn key_file_name(raw: &str) -> Result<String> {
    let s = raw.trim();
    let ok = !s.is_empty()
        && s.len() <= 100
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
        && !s.starts_with(['.', '-']);
    if !ok {
        return Err(AppError::invalid("Use letters, digits, dots, hyphens and underscores for the file name."));
    }
    let reserved = ["config", "known_hosts", "known_hosts.old", "authorized_keys", "environment", "rc"];
    // Windows and macOS see "Config" and "config" as the same file.
    let lower = s.to_ascii_lowercase();
    if cfg!(windows) && (s.ends_with('.') || is_device(&lower)) {
        return Err(AppError::invalid("Windows does not allow that file name.").hint("Pick a different name."));
    }
    if lower.ends_with(".pub") || reserved.contains(&lower.as_str()) {
        return Err(AppError::invalid("That file name has another meaning in the .ssh folder.")
            .hint("Pick a different name. The .pub file is created for you."));
    }
    Ok(s.to_string())
}

fn advanced(a: &mut Advanced) -> Result<()> {
    a.connect_timeout_secs = a.connect_timeout_secs.clamp(3, 120);
    a.keepalive_secs = a.keepalive_secs.min(3600);
    a.term = a.term.trim().to_string();
    if a.term.is_empty() {
        a.term = "xterm-256color".into();
    }
    if !a.term.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '+')) {
        return Err(AppError::invalid("That terminal type is not valid. xterm-256color works almost everywhere."));
    }
    if a.startup_command.len() > 4096 || a.startup_command.contains('\0') {
        return Err(AppError::invalid("The startup command is too long."));
    }
    a.env.retain(|e| !e.name.trim().is_empty());
    for e in &mut a.env {
        e.name = e.name.trim().to_string();
        let ok = e.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !e.name.starts_with(|c: char| c.is_ascii_digit());
        if !ok || has_control(&e.value) {
            return Err(AppError::invalid(format!("\"{}\" is not a valid environment variable.", e.name)));
        }
    }
    Ok(())
}

/// A serial port, and no other kind of file. The names of both systems are fine on either, because
/// a backup may come from the other one.
fn serial_port(raw: &str) -> Result<String> {
    let s = raw.trim();
    let com = s.to_ascii_uppercase();
    if com.strip_prefix("COM").and_then(|n| n.parse::<u16>().ok().filter(|v| v.to_string() == n)).is_some_and(|n| (1..=256).contains(&n)) {
        return Ok(com);
    }
    let name = s.strip_prefix("/dev/").unwrap_or(s);
    let ok = (name.starts_with("cu.") || name.starts_with("tty") || name.starts_with("pts/"))
        && name.len() <= 120
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'));
    if !ok {
        return Err(AppError::invalid("Choose a serial port.").hint(if cfg!(windows) {
            "Its name is COM and a number, for example COM3. Device Manager lists them under Ports."
        } else {
            "On a Mac its name starts with /dev/cu, for example /dev/cu.usbserial-110."
        }));
    }
    Ok(format!("/dev/{name}"))
}

/// What only SSH has is dropped, so that nothing stays in force out of sight.
fn plain(p: &mut Profile) -> Result<()> {
    (p.auth, p.key_id) = (AuthMethod::Password, None);
    p.proxy_command.clear();
    p.advanced.env.clear();
    p.advanced.startup_command.clear();
    (p.advanced.tmux, p.advanced.forward_agent, p.advanced.forward_x11) = (false, false, false);
    p.username = if p.username.trim().is_empty() { String::new() } else { username(&p.username)? };
    if p.protocol != Protocol::Ftp {
        p.encryption = Encryption::default();
    }
    if p.protocol == Protocol::Serial {
        p.jumps.clear();
        p.port = 0;
        p.hostname = serial_port(&p.hostname)?;
        let l = &p.line;
        if !(50..=4_000_000).contains(&l.speed) || !(5..=8).contains(&l.data_bits) || !(1..=2).contains(&l.stop_bits) {
            return Err(AppError::invalid("Those serial settings are not possible.").hint("115200 with 8 data bits, no parity and 1 stop bit suits most equipment."));
        }
    } else {
        p.hostname = hostname(&p.hostname)?;
        port(p.port)?;
    }
    Ok(())
}

pub fn profile(p: &mut Profile) -> Result<()> {
    p.name = label(&p.name, "profile", 60)?;
    if p.protocol == Protocol::Ssh {
        p.encryption = Encryption::default();
        p.hostname = hostname(&p.hostname)?;
        p.username = username(&p.username)?;
        port(p.port)?;
    } else {
        plain(p)?;
    }
    if p.jumps.len() > 8 {
        return Err(AppError::invalid("A connection can pass through at most 8 machines."));
    }
    for j in &mut p.jumps {
        if let Jump::Address { hostname: h, port: prt, username: u } = j {
            *h = hostname(h)?;
            port(*prt)?;
            if let Some(name) = u {
                *u = if name.trim().is_empty() { None } else { Some(username(name)?) };
            }
        }
    }
    p.proxy_command = p.proxy_command.trim().to_string();
    if !p.proxy_command.is_empty() {
        if p.proxy_command.len() > 2000 || has_control(&p.proxy_command) {
            return Err(AppError::invalid("The proxy command must be a single line."));
        }
        if !p.jumps.is_empty() {
            return Err(AppError::invalid("Use either jump hosts or a proxy command, not both."));
        }
    }
    advanced(&mut p.advanced)
}

pub fn forward(f: &mut Forward) -> Result<()> {
    f.name = f.name.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    port(f.listen_port)?;
    if f.kind == ForwardKind::Dynamic {
        (f.target_host, f.target_port) = (String::new(), 0);
        return Ok(());
    }
    if f.target_host.trim().is_empty() {
        f.target_host = "localhost".into();
    }
    f.target_host = hostname(&f.target_host)?;
    port(f.target_port)?;
    Ok(())
}

pub fn command(c: &mut SavedCommand) -> Result<()> {
    c.command = c.command.trim().replace("\r\n", "\n");
    if c.command.is_empty() {
        return Err(AppError::invalid("Enter the command to save."));
    }
    if c.command.len() > 8000 || c.command.chars().any(|x| x.is_control() && x != '\n' && x != '\t') {
        return Err(AppError::invalid("That command is too long or has odd characters."));
    }
    if c.name.trim().is_empty() {
        c.name = c.command.lines().next().unwrap_or_default().chars().take(60).collect();
    }
    c.name = label(&c.name, "command", 80)?;
    Ok(())
}

pub fn host(h: &mut Host) -> Result<()> {
    h.name = label(&h.name, "host", 80)?;
    h.description = h.description.trim().chars().take(300).collect();
    h.notes = h.notes.chars().take(20_000).collect();
    let mut tags: Vec<String> = vec![];
    for t in &h.tags {
        let t = t.trim().trim_start_matches('#').trim();
        if !t.is_empty()
            && !has_control(t)
            && t.chars().count() <= 40
            && !tags.iter().any(|x| x.eq_ignore_ascii_case(t))
        {
            tags.push(t.to_string());
        }
    }
    h.tags = tags;
    if h.profiles.is_empty() {
        return Err(AppError::invalid("A host needs at least one connection profile."));
    }
    for p in &mut h.profiles {
        profile(p)?;
    }
    Ok(())
}

/// Text from a server or a file, made safe to show: control characters and direction
/// overrides are removed so it cannot disguise itself.
pub fn printable(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            *c == '\n'
                || *c == '\t'
                || !(c.is_control() || matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
        })
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostnames() {
        for ok in ["dgx.example.edu", "10.0.0.4", "::1", "[fe80::1%en0]", "my_host", "bücher.example"] {
            assert!(hostname(ok).is_ok(), "{ok}");
        }
        assert_eq!(hostname("[::1]").unwrap(), "::1");
        for bad in ["", "-oProxyCommand=x", "a b", "a;b", "$(id)", "host:22", "a..b", "a/b", "`x`", "a\nb"] {
            assert!(hostname(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_names() {
        for ok in ["id_ed25519", "lab-dgx", "a.b"] {
            assert!(key_file_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "../x", "a/b", ".hidden", "-f", "config", "Config", "x.pub", "x.PUB", "known_hosts", "a b"] {
            assert!(key_file_name(bad).is_err(), "{bad}");
        }
        for device in ["nul", "CON", "com1", "Lpt9.key", "aux.txt", "dot."] {
            assert_eq!(key_file_name(device).is_err(), cfg!(windows), "{device}");
        }
        assert!(key_file_name("com10").is_ok() && key_file_name("console").is_ok());
    }

    #[test]
    fn strips_disguises() {
        assert_eq!(printable("ok\u{1b}[31m\u{202e}txt", 99), "ok[31mtxt");
    }
}
