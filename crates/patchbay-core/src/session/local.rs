//! A terminal on this computer.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::mpsc;

use super::Sink;
use super::shell::{Controls, End, Input};
use crate::error::{AppError, Code, Result};

fn failed(e: impl std::fmt::Display) -> AppError {
    AppError::new(Code::Io, format!("Could not open a terminal on this computer: {e}."))
}

pub async fn run(home: &Path, controls: &Arc<Controls>, mut input: mpsc::Receiver<Input>, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let size = || {
        let (cols, rows) = *controls.size.lock().unwrap();
        PtySize { cols: cols as u16, rows: rows as u16, pixel_width: 0, pixel_height: 0 }
    };
    let pair = native_pty_system().openpty(size()).map_err(failed)?;
    // The user's own shell, started the way Terminal starts it.
    #[cfg(not(windows))]
    let mut cmd = CommandBuilder::new_default_prog();
    // Windows has no setting for that, so this is what Windows Terminal opens.
    #[cfg(windows)]
    let mut cmd = match crate::external::windows::Shell::PowerShell.program() {
        Some(p) => {
            let mut c = CommandBuilder::new(p);
            c.arg("-NoLogo");
            c
        }
        None => CommandBuilder::new_default_prog(),
    };
    cmd.cwd(home);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Patchbay");
    if cfg!(not(windows)) && std::env::var_os("LANG").is_none() {
        // Apps opened from the Dock have no language set, which breaks accented letters.
        cmd.env("LANG", "en_US.UTF-8");
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(failed)?;
    let mut killer = child.clone_killer();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(failed)?;
    let mut writer = pair.master.take_writer().map_err(failed)?;
    ready();

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(8);
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            // Windows does not let go of a terminal until all it wrote has been read.
            if out_tx.blocking_send(buf[..n].to_vec()).is_err() && cfg!(not(windows)) {
                break;
            }
        }
    });
    let (in_tx, mut in_rx) = mpsc::channel::<Bytes>(64);
    std::thread::spawn(move || {
        while let Some(b) = in_rx.blocking_recv() {
            if writer.write_all(&b).and_then(|()| writer.flush()).is_err() {
                break;
            }
        }
    });
    let (exit_tx, mut exit_rx) = mpsc::channel(1);
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    std::thread::spawn(move || {
        let status = child.wait().ok().map(|s| s.exit_code());
        flag.store(true, Ordering::Release);
        let _ = exit_tx.blocking_send(status);
    });

    let master = pair.master;
    let mut typing = Box::pin(async move {
        while let Some(i) = input.recv().await {
            match i {
                Input::Data(b) | Input::Secret(b) => {
                    if in_tx.send(b).await.is_err() {
                        break;
                    }
                }
                Input::Break => {}
                Input::Resize => {
                    let _ = master.resize(size());
                }
            }
        }
        std::future::pending::<()>().await
    });
    let showing = async {
        let mut status = None;
        loop {
            controls.backlog.wait_for_room().await;
            tokio::select! {
                biased;
                b = out_rx.recv() => match b {
                    Some(b) => {
                        controls.backlog.add(b.len());
                        sink.data(b.into());
                    }
                    None => break,
                },
                s = exit_rx.recv(), if status.is_none() => {
                    status = Some(s.flatten());
                    // A program left in the background can hold the terminal open for ever.
                    while let Ok(Some(b)) = tokio::time::timeout(Duration::from_millis(100), out_rx.recv()).await {
                        controls.backlog.add(b.len());
                        sink.data(b.into());
                    }
                    break;
                }
            }
        }
        match status {
            Some(s) => s,
            None => tokio::time::timeout(Duration::from_secs(2), exit_rx.recv()).await.ok().flatten().flatten(),
        }
    };
    let end = tokio::select! {
        status = showing => End::Exited(status),
        () = &mut typing => unreachable!("typing never finishes"),
        () = controls.cancel.cancelled() => End::ByUser,
    };
    if !gone.load(Ordering::Acquire) {
        // A hangup, as when a terminal window is closed.
        let _ = killer.kill();
    }
    // In this order, so that nothing waits for output to be read while the terminal closes.
    drop(out_rx);
    drop(typing);
    Ok(end)
}
