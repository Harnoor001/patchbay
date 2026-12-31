//! A terminal on a serial port, for the console of a switch, a board or a server.

use std::io::{ErrorKind, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use serde::Serialize;
use serialport::{DataBits, FlowControl, SerialPort, SerialPortType, StopBits};
use tokio::sync::mpsc;

use super::Sink;
use super::shell::{Controls, End, Input};
use crate::error::{AppError, Code, Result};
use crate::model::{Flow, Line, Parity};

#[derive(Debug, Serialize)]
pub struct Port {
    pub path: String,
    /// What the adapter calls itself, if it is a USB one.
    pub name: Option<String>,
}

/// The ports of this computer, USB adapters first.
pub fn ports() -> Vec<Port> {
    let mut all: Vec<Port> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // On a Mac every port is there twice, and the "tty" one waits for a modem to pick up.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .map(|p| Port {
            path: p.port_name,
            name: match p.port_type {
                SerialPortType::UsbPort(u) => Some(u.product.or(u.manufacturer).unwrap_or_else(|| "USB adapter".into())),
                _ => None,
            },
        })
        .collect();
    all.sort_by_key(|p| (p.name.is_none(), p.path.clone()));
    all
}

/// Whether the port is there, though another program may be using it.
pub fn present(path: &str) -> bool {
    // Windows' ports are not files, so they can only be looked up.
    if cfg!(windows) { ports().iter().any(|p| p.path.eq_ignore_ascii_case(path)) } else { std::path::Path::new(path).exists() }
}

/// How long one read may take. On Windows a port does one thing at a time, so typing waits for this.
const PATIENCE: Duration = Duration::from_millis(if cfg!(windows) { 15 } else { 150 });

fn is_pseudo(path: &str) -> bool {
    path.strip_prefix("/dev/ttys").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit())) || path.starts_with("/dev/pts/")
}

fn explain(path: &str, e: &serialport::Error) -> AppError {
    let name = path.trim_start_matches("/dev/");
    // Windows says the same for both, apart from a sentence in the user's own language.
    let taken = if cfg!(windows) { present(path) } else { e.to_string().contains("busy") || e.to_string().contains("lock") };
    match e.kind {
        serialport::ErrorKind::NoDevice if taken => {
            AppError::new(Code::Refused, format!("Another program is using {name}.")).hint("Close it there first. Only one program at a time can use a serial port.")
        }
        serialport::ErrorKind::NoDevice | serialport::ErrorKind::Io(ErrorKind::NotFound) => {
            AppError::new(Code::Unreachable, format!("{name} is not plugged in.")).hint("Plug in the adapter, or choose another port.")
        }
        serialport::ErrorKind::Io(ErrorKind::PermissionDenied) => AppError::new(Code::Io, format!("This account may not use {name}.")),
        _ => AppError::new(Code::Io, format!("Could not open {name}: {e}.")),
    }
}

pub fn open(path: &str, line: &Line) -> Result<Box<dyn SerialPort>> {
    // A pseudo port, as a virtual machine has, runs at no particular speed and refuses to be told.
    let speed = if is_pseudo(path) { 0 } else { line.speed };
    serialport::new(path, speed)
        .data_bits(match line.data_bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            _ => DataBits::Eight,
        })
        .stop_bits(if line.stop_bits == 2 { StopBits::Two } else { StopBits::One })
        .parity(match line.parity {
            Parity::None => serialport::Parity::None,
            Parity::Odd => serialport::Parity::Odd,
            Parity::Even => serialport::Parity::Even,
        })
        .flow_control(match line.flow {
            Flow::None => FlowControl::None,
            Flow::Software => FlowControl::Software,
            Flow::Hardware => FlowControl::Hardware,
        })
        .timeout(PATIENCE)
        .open()
        .map_err(|e| explain(path, &e))
}

enum Out {
    Text(Bytes),
    Break,
}

pub async fn run(port: Box<dyn SerialPort>, controls: &Arc<Controls>, mut input: mpsc::Receiver<Input>, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let mut writer = port.try_clone().map_err(|e| AppError::new(Code::Io, format!("Could not use the port: {e}.")))?;
    let mut reader = port;
    let over = Arc::new(AtomicBool::new(false));
    let (heard_tx, mut heard) = mpsc::channel::<std::io::Result<Bytes>>(8);
    let (say, mut said) = mpsc::channel::<Out>(64);
    let (stop, trouble) = (over.clone(), heard_tx.clone());
    let listening = std::thread::spawn(move || {
        let mut buf = vec![0; 16 * 1024];
        while !stop.load(Ordering::Acquire) {
            let got = match reader.read(&mut buf) {
                Ok(0) => Err(ErrorKind::BrokenPipe.into()),
                Ok(n) => Ok(Bytes::copy_from_slice(&buf[..n])),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
                Err(e) => Err(e),
            };
            let last = got.is_err();
            if heard_tx.blocking_send(got).is_err() || last {
                return;
            }
        }
    });
    let stop = over.clone();
    let speaking = std::thread::spawn(move || {
        while let Some(out) = said.blocking_recv() {
            let done = match out {
                Out::Break => {
                    let _ = writer.set_break();
                    std::thread::sleep(Duration::from_millis(300));
                    let _ = writer.clear_break();
                    Ok(())
                }
                Out::Text(b) => send(&mut *writer, &b, &stop),
            };
            if let Err(e) = done {
                let _ = trouble.blocking_send(Err(e));
                return;
            }
        }
    });
    ready();
    let typing = async move {
        while let Some(i) = input.recv().await {
            let out = match i {
                Input::Data(b) | Input::Secret(b) => Out::Text(b),
                Input::Break => Out::Break,
                Input::Resize => continue,
            };
            if say.send(out).await.is_err() {
                break;
            }
        }
        std::future::pending::<()>().await
    };
    let showing = async {
        loop {
            controls.backlog.wait_for_room().await;
            match heard.recv().await {
                Some(Ok(b)) => {
                    controls.backlog.add(b.len());
                    sink.data(b);
                }
                _ => return End::Lost("The serial port was unplugged.".into()),
            }
        }
    };
    let end = tokio::select! {
        end = showing => end,
        () = typing => unreachable!("typing never finishes"),
        () = controls.cancel.cancelled() => End::ByUser,
    };
    over.store(true, Ordering::Release);
    // The port is free again only once both have let go of it, and someone may want it right away.
    drop(heard);
    let _ = tokio::task::spawn_blocking(move || (listening.join(), speaking.join())).await;
    Ok(end)
}

/// The other side may hold the line for as long as it likes, so only an ended session gives up.
fn send(port: &mut dyn SerialPort, mut bytes: &[u8], stop: &AtomicBool) -> std::io::Result<()> {
    while !bytes.is_empty() && !stop.load(Ordering::Acquire) {
        match port.write(bytes) {
            Ok(n) => bytes = &bytes[n..],
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
