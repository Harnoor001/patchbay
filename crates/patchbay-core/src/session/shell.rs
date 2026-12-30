//! The interactive shell: bytes in, bytes out, resizing, and a clean end.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures::FutureExt;
use russh::{ChannelMsg, Pty};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
use super::Sink;
use crate::error::{AppError, Code, Result};
use crate::model::Advanced;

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

    async fn wait_for_room(&self) {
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
    Resize,
}

/// The app's grip on a running session.
pub struct Controls {
    pub input: mpsc::Sender<Input>,
    pub size: Mutex<(u32, u32)>,
    pub backlog: Backlog,
    pub cancel: CancellationToken,
}

pub enum End {
    /// The remote shell finished, with its exit status if it gave one.
    Exited(Option<u32>),
    ByUser,
    Lost(String),
}

fn refused(what: &str) -> AppError {
    AppError::new(Code::ChannelRefused, format!("Signed in, but the server refused to open {what}."))
        .hint("This account may only be allowed to transfer files or forward ports.")
}

pub async fn run(
    conn: &Connection,
    advanced: &Advanced,
    controls: &Arc<Controls>,
    mut input: mpsc::Receiver<Input>,
    sink: &Arc<dyn Sink>,
    ready: impl FnOnce(),
) -> Result<End> {
    let channel = conn.target().channel_open_session().await.map_err(|_| refused("a session"))?;
    for e in &advanced.env {
        // Servers accept only the names in their AcceptEnv list, and do not say so.
        let _ = channel.set_env(false, e.name.clone(), e.value.clone()).await;
    }
    let (cols, rows) = *controls.size.lock().unwrap();
    let modes = [(Pty::IUTF8, 1), (Pty::TTY_OP_ISPEED, 38_400), (Pty::TTY_OP_OSPEED, 38_400)];
    let (mut read, write) = channel.split();
    let mut early = vec![];
    write.request_pty(true, &advanced.term, cols, rows, 0, 0, &modes).await.map_err(|_| refused("a terminal"))?;
    if !accepted(&mut read, &mut early).await {
        return Err(refused("a terminal"));
    }
    write.request_shell(true).await.map_err(|_| refused("a shell"))?;
    if !accepted(&mut read, &mut early).await {
        return Err(refused("a shell"));
    }
    ready();
    for bytes in early {
        controls.backlog.pending.fetch_add(bytes.len(), Ordering::AcqRel);
        sink.data(bytes);
    }
    if !advanced.startup_command.trim().is_empty() {
        let line = format!("{}\n", advanced.startup_command.trim_end());
        let _ = write.data_bytes(line.into_bytes()).await;
    }

    let writer = async {
        let mut sent = (cols, rows);
        while let Some(i) = input.recv().await {
            let ok = match i {
                Input::Data(b) => write.data_bytes(b).await.is_ok(),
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
                controls.backlog.pending.fetch_add(out.len(), Ordering::AcqRel);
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
