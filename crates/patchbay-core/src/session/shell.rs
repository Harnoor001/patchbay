//! Terminals and commands: bytes in, bytes out, resizing, and a clean end.

use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures::FutureExt;
use russh::client::Msg;
use russh::{Channel, ChannelMsg, Pty};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
use super::files::Files;
use super::{Event, Sink, x11};
use crate::error::{AppError, Code, Result};
use crate::model::Advanced;
use crate::secrets::Secret;

/// How far the terminal may fall behind before the server is made to wait.
const HIGH_WATER: usize = 1024 * 1024;
const LOW_WATER: usize = 256 * 1024;
const MAX_CHUNK: usize = 64 * 1024;

/// Counts output the terminal has not drawn yet, so a flood of text cannot fill memory or make
/// Ctrl-C feel dead.
#[derive(Default)]
pub struct Backlog {
    pending: AtomicUsize,
    drained: Notify,
}

impl Backlog {
    pub fn drawn(&self, n: usize) {
        let before = self.pending.try_update(Ordering::AcqRel, Ordering::Acquire, |p| Some(p.saturating_sub(n))).unwrap_or(0);
        if before.saturating_sub(n) <= LOW_WATER {
            self.drained.notify_one();
        }
    }

    pub(super) fn add(&self, n: usize) {
        self.pending.fetch_add(n, Ordering::AcqRel);
    }

    pub(super) async fn wait_for_room(&self) {
        if self.pending.load(Ordering::Acquire) < HIGH_WATER {
            return;
        }
        while self.pending.load(Ordering::Acquire) > LOW_WATER {
            self.drained.notified().await;
        }
    }
}

pub enum Input {
    Data(Bytes),
    /// A password that Patchbay types. It is never shown, even where typing is.
    Secret(Bytes),
    /// The long pause that gets the attention of a router or a boot loader. Not for SSH.
    Break,
    Resize,
}

/// The app's grip on a running session.
pub struct Controls {
    pub input: mpsc::Sender<Input>,
    pub size: Mutex<(u32, u32)>,
    pub backlog: Backlog,
    pub cancel: CancellationToken,
    /// The connection in use, once there is one.
    pub link: Mutex<Weak<Connection>>,
    /// Set in a session that is for moving files.
    pub files: Mutex<Option<Arc<Files>>>,
    /// The host and profile whose password may be entered here. Only in a terminal on that host.
    pub account: Mutex<Option<(String, String)>>,
    /// A password that was just entered, until the server is seen to accept it.
    pub unproven: Mutex<Option<Secret>>,
}

/// What to run once signed in.
pub enum Start {
    /// The user's usual shell. With `tmux`, inside the tmux session of that name.
    Shell { tmux: Option<String> },
    /// A command that expects a terminal.
    Terminal(String),
    /// A command that does not, and gets no input.
    Plain(String),
}

pub enum End {
    /// The remote shell finished, with its exit status if it gave one.
    Exited(Option<u32>),
    ByUser,
    Lost(String),
}

/// For a shell command line: inside single quotes only the quote itself is special.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Where tmux is on the server. The folders are ones a non-interactive shell often leaves out.
async fn find_tmux(conn: &Connection) -> Option<String> {
    let find = "sh -c 'PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:$HOME/.local/bin:$HOME/bin\"; command -v tmux'";
    let out = conn.exec(find, &[], Duration::from_secs(8)).await.ok()?;
    let path = out.text().trim().to_string();
    let plain = path.starts_with('/') && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c));
    (out.ok() && plain).then_some(path)
}

/// Goes back to the named session, or makes it. The startup command runs only when it is made.
fn tmux_command(tmux: &str, name: &str, startup: &str, (cols, rows): (u32, u32)) -> String {
    // Digits and backslashes mean the same in every shell, whatever the command itself holds.
    let octal: String = startup.trim_end().bytes().map(|b| format!("\\{b:03o}")).collect();
    let start = if octal.is_empty() {
        String::new()
    } else {
        format!("{tmux} send-keys -t {name} -l \"$(printf \"{octal}\")\"; {tmux} send-keys -t {name} Enter; ")
    };
    format!(
        "sh -c '{tmux} has-session -t ={name} 2>/dev/null || {{ {tmux} -u new-session -d -s {name} -x {cols} -y {rows}; {start}}}; exec {tmux} -u attach-session -t ={name}'"
    )
}

fn refused(what: &str) -> AppError {
    AppError::new(Code::ChannelRefused, format!("Signed in, but the server refused to open {what}."))
        .hint("This account may only be allowed to transfer files or forward ports.")
}

#[allow(clippy::too_many_arguments)] // Each one is a different thing the session needs.
pub async fn run(
    conn: &Connection,
    channel: Channel<Msg>,
    start: Start,
    advanced: &Advanced,
    controls: &Arc<Controls>,
    mut input: mpsc::Receiver<Input>,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    for e in &advanced.env {
        // Servers accept only the names in their AcceptEnv list, and do not say so.
        let _ = channel.set_env(false, e.name.clone(), e.value.clone()).await;
    }
    let (cols, rows) = *controls.size.lock().unwrap();
    let modes = [(Pty::IUTF8, 1), (Pty::TTY_OP_ISPEED, 38_400), (Pty::TTY_OP_OSPEED, 38_400)];
    let (mut read, write) = channel.split();
    let mut early = vec![];
    if !matches!(start, Start::Plain(_)) {
        if advanced.forward_agent {
            // Servers may not allow it, and that is no reason to stop.
            let _ = write.agent_forward(false).await;
        }
        write.request_pty(true, &advanced.term, cols, rows, 0, 0, &modes).await.map_err(|_| refused("a terminal"))?;
        if !accepted(&mut read, &mut early).await {
            return Err(refused("a terminal"));
        }
        if let Some(cookie) = conn.display_cookie().filter(|_| advanced.forward_x11) {
            let _ = write.request_x11(true, false, x11::PROTOCOL, cookie, 0).await;
            if !accepted(&mut read, &mut early).await {
                sink.event(Event::Notice { message: "This server does not show windows here. Whoever runs it has to install xauth and set \u{201c}X11Forwarding yes\u{201d}.".into() });
            }
        }
    }
    let mut startup = matches!(start, Start::Shell { .. }).then(|| advanced.startup_command.trim_end()).filter(|s| !s.trim().is_empty());
    let plain = matches!(start, Start::Plain(_));
    let command = match start {
        Start::Shell { tmux: Some(name) } => match find_tmux(conn).await {
            Some(tmux) => Some(tmux_command(&tmux, &name, startup.take().unwrap_or_default(), (cols, rows))),
            None => {
                sink.event(Event::Notice { message: "tmux is not installed on this server, so this is an ordinary shell. It will end if the connection drops.".into() });
                None
            }
        },
        Start::Shell { tmux: None } => None,
        Start::Terminal(c) | Start::Plain(c) => Some(c),
    };
    let asked = match &command {
        Some(c) => write.exec(true, c.as_str()).await,
        None => write.request_shell(true).await,
    };
    let what = if command.is_some() { "a command" } else { "a shell" };
    asked.map_err(|_| refused(what))?;
    if !accepted(&mut read, &mut early).await {
        return Err(refused(what));
    }
    if plain {
        // Otherwise a command that reads its input would wait for ever.
        let _ = write.eof().await;
    }
    ready();
    for bytes in early {
        controls.backlog.add(bytes.len());
        sink.data(bytes);
    }
    if let Some(s) = startup {
        let _ = write.data_bytes(format!("{s}\n").into_bytes()).await;
    }

    let writer = async {
        let mut sent = (cols, rows);
        while let Some(i) = input.recv().await {
            let ok = match i {
                Input::Data(b) | Input::Secret(b) => write.data_bytes(b).await.is_ok(),
                Input::Break => true,
                Input::Resize => {
                    let now = *controls.size.lock().unwrap();
                    let changed = now != sent;
                    sent = now;
                    !changed || write.window_change(now.0, now.1, 0, 0).await.is_ok()
                }
            };
            if !ok {
                break;
            }
        }
        // Reading decides when the session is over.
        std::future::pending::<()>().await
    };

    let reader = async {
        let mut status = None;
        let mut closed = false;
        loop {
            controls.backlog.wait_for_room().await;
            let Some(first) = read.wait().await else { break };
            let mut next = Some(first);
            let mut out = BytesMut::new();
            // Join whatever has already arrived, so a busy program costs fewer, larger messages.
            while let Some(m) = next.take() {
                match m {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => out.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::ExitSignal { .. } => status = status.or(Some(255)),
                    ChannelMsg::Close => closed = true,
                    _ => {}
                }
                if !closed && out.len() < MAX_CHUNK {
                    next = read.wait().now_or_never().flatten();
                }
            }
            if !out.is_empty() {
                controls.backlog.add(out.len());
                sink.data(out.freeze());
            }
            if closed {
                break;
            }
        }
        if closed || status.is_some() {
            End::Exited(status)
        } else {
            // The protocol task records its reason just after it drops the channel.
            for _ in 0..20 {
                if let Some(why) = conn.end_reason() {
                    return End::Lost(why);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            End::Lost("The connection was lost.".into())
        }
    };

    let end = tokio::select! {
        end = reader => end,
        () = writer => unreachable!("the writer never finishes"),
        () = controls.cancel.cancelled() => End::ByUser,
    };
    if matches!(end, End::ByUser) {
        let bye = async {
            let _ = write.eof().await;
            let _ = write.close().await;
        };
        let _ = tokio::time::timeout(Duration::from_millis(500), bye).await;
    }
    Ok(end)
}

async fn accepted(read: &mut russh::ChannelReadHalf, early: &mut Vec<Bytes>) -> bool {
    loop {
        match read.wait().await {
            Some(ChannelMsg::Success) => return true,
            Some(ChannelMsg::Data { data }) => early.push(data),
            Some(ChannelMsg::Failure | ChannelMsg::Close) | None => return false,
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_and_tmux() {
        #[cfg(unix)]
        for s in ["plain", "it's; $(id) `x` \\ \"q\"", "''", ""] {
            let out = std::process::Command::new("/bin/sh").args(["-c", &format!("printf %s {}", sh_quote(s))]).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), s);
        }
        let c = tmux_command("/usr/bin/tmux", "patchbay-2", "echo 'a b' $(id)", (80, 24));
        // Whatever the startup command holds, the line has one quoted part and no way out of it.
        assert_eq!(c.matches('\'').count(), 2);
        assert!(c.ends_with('\'') && !c.contains("$(id)") && c.contains("attach-session -t =patchbay-2"));
    }

    #[tokio::test]
    async fn backlog_pauses_and_resumes() {
        let b = Arc::new(Backlog::default());
        b.wait_for_room().await;
        b.pending.store(HIGH_WATER + 1, Ordering::Release);
        assert!(b.wait_for_room().now_or_never().is_none());
        let waiting = tokio::spawn({
            let b = b.clone();
            async move { b.wait_for_room().await }
        });
        tokio::task::yield_now().await;
        b.drawn(HIGH_WATER);
        tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap().unwrap();
        b.drawn(usize::MAX);
        assert_eq!(b.pending.load(Ordering::Acquire), 0);
    }
}
