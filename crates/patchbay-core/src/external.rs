//! Opening a connection in another terminal app, such as iTerm.
//!
//! The other app runs the system's `ssh`. Everything about the connection goes into a small
//! config file that ssh reads, so the only thing a shell ever sees is the path of that file.
//! On Windows, not even that: the shells there get it from an environment variable.
//! Saved passwords are not passed on: there is no safe way to hand one to another program.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{AppError, Result};
use crate::files;
use crate::model::{Advanced, AuthMethod, EnvVar};
use crate::session::connect::Hop;

/// The name of the connection inside the config file.
pub const TARGET: &str = "patchbay-target";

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

/// A file's path. Every version of ssh reads slashes the same way, unlike backslashes.
fn file(path: &str) -> Result<String> {
    quote(&literal(&if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() })?)
}

/// `NAME=value`. Whether ssh expands `%` here depends on its version, and the one that comes with
/// Windows does not, so there is no spelling that always works.
fn variable(e: &EnvVar) -> Result<String> {
    if cfg!(windows) && e.value.contains('%') {
        return Err(AppError::invalid(format!("The environment variable {} contains \u{201c}%\u{201d}, which ssh may change.", e.name))
            .hint("Open it in Patchbay\u{2019}s own terminal instead."));
    }
    quote(&literal(&format!("{}={}", e.name, e.value))?)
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
        set("UserKnownHostsFile", &file(&known_hosts.display().to_string())?);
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
                set("IdentityFile", &file(path)?);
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
            let vars = advanced.env.iter().map(variable).collect::<Result<Vec<_>>>()?;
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

/// The folder a config is in, and its name there. For a jump host, ssh starts itself again with the
/// same `-F`, but does not quote it. So it is run in that folder and given just the name, which
/// [`prepare`] made up from letters and digits, because the folder may well have a space in it.
fn apart(conf: &Path) -> (&Path, std::borrow::Cow<'_, str>) {
    (conf.parent().unwrap_or(Path::new(".")), conf.file_name().unwrap_or_default().to_string_lossy())
}

#[cfg(not(windows))]
fn launch_script(conf: &Path) -> String {
    let ssh = if cfg!(target_os = "macos") { "/usr/bin/ssh" } else { "ssh" };
    let (folder, name) = apart(conf);
    let quoted = folder.display().to_string().replace('\'', "'\\''");
    format!("#!/bin/sh\nclear\ncd '{quoted}' && exec {ssh} -F {name} {TARGET}\n")
}

/// Writes the config, and returns what to open. That is a launch file that any macOS terminal
/// runs, or on Windows the config itself, for [`windows::command`].
pub fn prepare(dir: &Path, config: &str) -> Result<PathBuf> {
    let oops = |e: &std::io::Error| AppError::io("prepare the connection", e);
    files::create_private_dir(dir).map_err(|e| oops(&e))?;
    tidy(dir);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let conf = dir.join(format!("{id}.conf"));
    files::write_new(&conf, config.as_bytes(), 0o600).map_err(|e| oops(&e))?;
    #[cfg(windows)]
    return Ok(conf);
    #[cfg(not(windows))]
    {
        let launch = dir.join(format!("{id}.command"));
        files::write_new(&launch, launch_script(&conf).as_bytes(), 0o700).map_err(|e| oops(&e))?;
        Ok(launch)
    }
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

/// The terminals that come with Windows, and how to start each one.
#[cfg(windows)]
pub mod windows {
    use std::ffi::OsString;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{TARGET, apart};

    const CREATE_NEW_CONSOLE: u32 = 0x10;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Shell {
        WindowsTerminal,
        PowerShell,
        CommandPrompt,
    }

    impl Shell {
        pub const ALL: [Self; 3] = [Self::WindowsTerminal, Self::PowerShell, Self::CommandPrompt];

        pub fn id(self) -> &'static str {
            match self {
                Self::WindowsTerminal => "windows-terminal",
                Self::PowerShell => "powershell",
                Self::CommandPrompt => "cmd",
            }
        }

        pub fn name(self) -> &'static str {
            match self {
                Self::WindowsTerminal => "Windows Terminal",
                Self::PowerShell => "PowerShell",
                Self::CommandPrompt => "Command Prompt",
            }
        }

        /// Where it is installed, if it is.
        pub fn program(self) -> Option<PathBuf> {
            match self {
                // Store apps appear as a special kind of link that only a link-aware check can see.
                Self::WindowsTerminal => on_path("wt.exe"),
                Self::PowerShell => on_path("pwsh.exe").or_else(|| system(r"WindowsPowerShell\v1.0\powershell.exe")),
                Self::CommandPrompt => system("cmd.exe"),
            }
        }
    }

    /// A program that is part of Windows.
    pub fn system(file: &str) -> Option<PathBuf> {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        Some(Path::new(&root).join("System32").join(file)).filter(|p| p.is_file())
    }

    fn on_path(file: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(file)).find(|p| p.symlink_metadata().is_ok())
    }

    /// Windows' own ssh, or another one such as Git's.
    pub fn ssh() -> Option<PathBuf> {
        system(r"OpenSSH\ssh.exe").or_else(|| on_path("ssh.exe"))
    }

    /// The command that opens `conf` in a new window. No shell is ever given a folder to interpret:
    /// the two that read their arguments as a script find ssh through the environment, and get the
    /// same text every time apart from the made-up name of the config.
    pub fn command(shell: Shell, program: &Path, ssh: &Path, conf: &Path) -> Command {
        let (folder, name) = apart(conf);
        let mut c = Command::new(program);
        match shell {
            Shell::WindowsTerminal => {
                // It takes a plain `;` as the start of another command.
                let plain = |p: &Path| OsString::from(p.display().to_string().replace(';', r"\;"));
                c.args(["new-tab", "--startingDirectory"]).arg(plain(folder)).arg(plain(ssh)).args(["-F", &name, TARGET]);
            }
            // These stay open afterwards, so an error from ssh can be read. Start-up scripts are
            // skipped, because they may change the folder.
            Shell::PowerShell => {
                c.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command"]).arg(format!("& $env:PATCHBAY_SSH -F {name} {TARGET}"));
            }
            Shell::CommandPrompt => {
                // A path cannot contain a quote, so nothing in it can end these.
                c.raw_arg(format!(r#"/d /k ""%PATCHBAY_SSH%" -F {name} {TARGET}""#));
            }
        }
        if shell != Shell::WindowsTerminal {
            c.env("PATCHBAY_SSH", ssh).current_dir(folder).creation_flags(CREATE_NEW_CONSOLE);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_made_up_name_follows_the_config_option() {
        let conf = Path::new("/Users/me/Application Support/it's/0a1b.conf");
        #[cfg(not(windows))]
        assert!(launch_script(conf).contains(r"cd '/Users/me/Application Support/it'\''s' && exec "));
        #[cfg(not(windows))]
        assert!(launch_script(conf).ends_with(" -F 0a1b.conf patchbay-target\n"));
        #[cfg(windows)]
        for shell in windows::Shell::ALL {
            let c = windows::command(shell, Path::new("x.exe"), Path::new(r"C:\a b\ssh.exe"), conf);
            let said: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            let said = said.join(" ");
            assert!(said.contains("-F 0a1b.conf patchbay-target"), "{said}");
            let in_a_shell = shell != windows::Shell::WindowsTerminal;
            assert_eq!(!said.contains("Application Support") && !said.contains("a b"), in_a_shell, "{said}");
        }
    }
}
