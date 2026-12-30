//! Opening a connection in another terminal app, such as iTerm.
//!
//! The other app runs the system's `ssh`. Everything about the connection goes into a small
//! config file that ssh reads, so the only thing a shell ever sees is the path of that file.
//! Saved passwords are not passed on: there is no safe way to hand one to another program.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{AppError, Result};
use crate::files;
use crate::model::{Advanced, AuthMethod};
use crate::session::connect::Hop;

const TARGET: &str = "patchbay-target";

/// Quotes a value for an ssh config file.
fn quote(v: &str) -> Result<String> {
    if v.chars().any(char::is_control) {
        return Err(AppError::invalid("This connection has a setting that another terminal cannot use."));
    }
    Ok(format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// For settings where ssh expands `%h` and `${NAME}`. The first can be escaped, the second cannot.
fn literal(v: &str) -> Result<String> {
    if v.contains("${") {
        return Err(AppError::invalid("A setting of this connection contains \u{201c}${\u{201d}, which ssh would replace with something else.")
            .hint("Open it in Patchbay\u{2019}s own terminal instead."));
    }
    Ok(v.replace('%', "%%"))
}

pub fn config(hops: &[Hop], advanced: &Advanced, known_hosts: &Path) -> Result<String> {
    let mut out = String::from("# Written by Patchbay for one connection. Holds no secrets and is safe to delete.\n");
    let last = hops.len().saturating_sub(1);
    let name = |i: usize| if i == last { TARGET.to_string() } else { format!("patchbay-hop-{}", i + 1) };
    for (i, h) in hops.iter().enumerate() {
        let mut set = |k: &str, v: &str| out.push_str(&format!("  {k} {v}\n"));
        set("\nHost", &name(i));
        set("HostName", &quote(&literal(&h.hostname)?)?);
        set("Port", &h.port.to_string());
        set("User", &quote(&h.username)?);
        set("ConnectTimeout", &h.timeout.as_secs().to_string());
        set("ServerAliveInterval", &h.keepalive.map_or(0, |k| k.as_secs()).to_string());
        set("UserKnownHostsFile", &quote(&literal(&known_hosts.display().to_string())?)?);
        if let Some(c) = &h.proxy_command {
            // ssh reads this line, and fills in the same tokens, itself.
            if c.chars().any(char::is_control) {
                return Err(AppError::invalid("The proxy command must be a single line."));
            }
            set("ProxyCommand", c);
        }
        match (h.auth, &h.key) {
            (AuthMethod::Key, Some(k)) => {
                // With only the .pub file here, ssh uses it to pick the right key from the agent.
                let path = k.private_path.as_ref().or(k.public_path.as_ref());
                let path = path.ok_or_else(|| AppError::not_found("key"))?;
                set("IdentityFile", &quote(&literal(path)?)?);
                set("IdentitiesOnly", "yes");
            }
            (AuthMethod::Password, _) => {
                set("PubkeyAuthentication", "no");
                set("PreferredAuthentications", "password,keyboard-interactive");
            }
            _ => {}
        }
        if i == last {
            if last > 0 {
                set("ProxyJump", &(0..last).map(name).collect::<Vec<_>>().join(","));
            }
            // One line for all of them: ssh ignores every SetEnv line after the first.
            let vars = advanced.env.iter().map(|e| quote(&literal(&format!("{}={}", e.name, e.value))?)).collect::<Result<Vec<_>>>()?;
            if !vars.is_empty() {
                set("SetEnv", &vars.join(" "));
            }
            if advanced.forward_agent {
                set("ForwardAgent", "yes");
            }
            if advanced.forward_x11 {
                set("ForwardX11", "yes");
                set("ForwardX11Trusted", "yes");
            }
            let run: Vec<&str> = advanced.startup_command.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if advanced.tmux {
                // Attaching must not run the startup command again, so tmux only gets the shell.
                set("RequestTTY", "yes");
                set("RemoteCommand", "sh -c 'command -v tmux >/dev/null 2>&1 && exec tmux -u new-session -A -s patchbay; exec \"$SHELL\" -l'");
            } else if !run.is_empty() {
                // Runs on the server, then leaves the user in their usual shell.
                set("RequestTTY", "yes");
                set("RemoteCommand", &format!("{}; exec \"$SHELL\" -l", run.join("; ")).replace('%', "%%"));
            }
        }
    }
    Ok(out)
}

fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "'\\''"))
}

/// Writes the config and a launch file that any macOS terminal can open. Returns the latter.
pub fn prepare(dir: &Path, config: &str) -> Result<PathBuf> {
    let oops = |e: &std::io::Error| AppError::io("prepare the connection", e);
    files::create_private_dir(dir).map_err(|e| oops(&e))?;
    tidy(dir);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let conf = dir.join(format!("{id}.conf"));
    let launch = dir.join(format!("{id}.command"));
    files::write_new(&conf, config.as_bytes(), 0o600).map_err(|e| oops(&e))?;
    let ssh = if cfg!(target_os = "macos") { "/usr/bin/ssh" } else { "ssh" };
    // For a jump host, ssh starts itself again with the same `-F`, and does not quote it. The folder
    // has a space in its name, so ssh runs inside it and gets only the name of the file.
    let script = format!("#!/bin/sh\nclear\ncd {} && exec {ssh} -F {id}.conf {TARGET}\n", sh_quote(dir));
    files::write_new(&launch, script.as_bytes(), 0o700).map_err(|e| oops(&e))?;
    Ok(launch)
}

/// Removes launch files this module wrote more than a day ago.
fn tidy(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let ours = p.extension().is_some_and(|x| x == "conf" || x == "command")
            && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit()));
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(86_400));
        if ours && old {
            let _ = std::fs::remove_file(p);
        }
    }
}
