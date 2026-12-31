//! Test-only. Serves the real core over a WebSocket on 127.0.0.1 so the real UI can be driven
//! by a headless browser. It is a separate program, is not a default build target, and is never
//! part of the app bundle. It works on a scratch folder, never on the user's `~/.ssh`.
//!
//! usage: patchbay-bridge <scratch-home> <port> <token> [agent-socket]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use patchbay_core::agent::Agent;
use patchbay_core::core::{Later, Note, TerminalApp};
use patchbay_core::secrets::MemoryStore;
use patchbay_core::session::{Event, Sink};
use patchbay_core::{AppError, Core, Paths, Platform, Result, rpc};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;

type Out = UnboundedSender<Message>;

/// Stands in for the operating system. What it is asked to do is written to files in the
/// scratch folder, where the tests can read it.
struct Fake {
    home: PathBuf,
    clipboard: Mutex<String>,
    out: Mutex<Option<Out>>,
}

impl Fake {
    fn note(&self, name: &str, text: &str) -> Result<()> {
        std::fs::write(self.home.join(name), text).map_err(|e| AppError::io("write a test file", &e))
    }
}

impl Platform for Fake {
    fn pick_key_file(&self, _: &Path) -> Later<Option<PathBuf>> {
        let p = self.home.join("pick-this");
        Box::pin(async move { std::fs::read_to_string(p).ok().map(|s| PathBuf::from(s.trim())) })
    }
    fn save_file(&self, _: &str, suggested: &str) -> Later<Option<PathBuf>> {
        let p = self.home.join("exports").join(suggested);
        Box::pin(async move {
            std::fs::create_dir_all(p.parent()?).ok()?;
            Some(p)
        })
    }
    fn pick_files(&self, _: bool) -> Later<Vec<PathBuf>> {
        let p = self.home.join("pick-files");
        Box::pin(async move { std::fs::read_to_string(p).unwrap_or_default().lines().map(PathBuf::from).collect() })
    }
    fn pick_folder(&self) -> Later<Option<PathBuf>> {
        let p = self.home.join("picked");
        Box::pin(async move { std::fs::create_dir_all(&p).ok().map(|()| p) })
    }
    fn discard(&self, paths: Vec<PathBuf>) -> Later<Result<()>> {
        let bin = self.home.join("Bin");
        Box::pin(async move {
            let _ = std::fs::create_dir_all(&bin);
            for p in paths {
                let _ = std::fs::rename(&p, bin.join(p.file_name().unwrap_or_default()));
            }
            Ok(())
        })
    }
    fn pick_backup(&self) -> Later<Option<PathBuf>> {
        let p = self.home.join("pick-backup");
        Box::pin(async move { std::fs::read_to_string(p).ok().map(|s| PathBuf::from(s.trim())) })
    }
    /// Says yes unless the test has left a file named `say-no`.
    fn confirm(&self, title: &str, message: &str, _: &str) -> Later<bool> {
        let _ = self.note("asked", &format!("{title}\n{message}"));
        let yes = !self.home.join("say-no").exists();
        Box::pin(async move { yes })
    }
    fn can_prove_owner(&self) -> bool {
        true
    }
    fn prove_owner(&self, reason: &str) -> Later<bool> {
        self.confirm("Touch ID", reason, "")
    }
    fn edit_text(&self, path: &Path) -> Result<()> {
        self.note("editing", &path.display().to_string())
    }
    fn copy_text(&self, text: &str) -> Result<()> {
        *self.clipboard.lock().unwrap() = text.into();
        self.note("clipboard", text)
    }
    fn read_text(&self) -> Result<String> {
        Ok(self.clipboard.lock().unwrap().clone())
    }
    fn share_text(&self, text: &str, _: (f64, f64)) -> Result<()> {
        self.note("shared", text)
    }
    fn can_share(&self) -> bool {
        true
    }
    fn reveal(&self, path: &Path) -> Result<()> {
        self.note("revealed", &path.display().to_string())
    }
    fn open_url(&self, url: &str) -> Result<()> {
        self.note("opened-url", url)
    }
    fn fetch_release(&self) -> Later<Option<String>> {
        let p = self.home.join("release");
        Box::pin(async move { std::fs::read_to_string(p).ok() })
    }
    fn can_update(&self) -> bool {
        true
    }
    fn update(&self, version: String) -> Later<Result<()>> {
        let done = self.note("updated-to", &version);
        Box::pin(async move { done })
    }
    /// What the test has written to `notifications`, or "ask".
    fn notifications(&self) -> Later<&'static str> {
        let now = std::fs::read_to_string(self.home.join("notifications")).unwrap_or_default();
        Box::pin(async move { ["on", "off"].into_iter().find(|s| *s == now.trim()).unwrap_or("ask") })
    }
    fn allow_notifications(&self) -> Later<bool> {
        let yes = !self.home.join("say-no").exists();
        let _ = self.note("notifications", if yes { "on" } else { "off" });
        Box::pin(async move { yes })
    }
    fn notify(&self, n: Note) -> Later<bool> {
        let shown = std::fs::read_to_string(self.home.join("notifications")).is_ok_and(|s| s.trim() == "on");
        if shown {
            use std::io::Write;
            let line = serde_json::to_string(&n).unwrap();
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.home.join("notified")).and_then(|mut f| writeln!(f, "{line}"));
        }
        Box::pin(async move { shown })
    }
    fn open_notification_settings(&self) -> Result<()> {
        self.note("opened-url", "notification settings")
    }
    fn display(&self) -> Option<patchbay_core::session::x11::Display> {
        None
    }
    fn terminals(&self) -> Vec<TerminalApp> {
        [("com.googlecode.iterm2", "iTerm"), ("com.apple.Terminal", "Terminal")].map(|(id, name)| TerminalApp { id: id.into(), name: name.into() }).into()
    }
    fn open_in_terminal(&self, app: &str, launch: &Path) -> Result<()> {
        self.note("opened-in", &format!("{app} {}", launch.display()))
    }
    fn changed(&self) {
        if let Some(out) = &*self.out.lock().unwrap() {
            let _ = out.send(Message::text(json!({ "changed": true }).to_string()));
        }
    }
}

struct WsSink {
    out: Out,
    id: String,
}

impl Sink for WsSink {
    fn event(&self, event: Event) {
        let _ = self.out.send(Message::text(json!({ "session": self.id, "event": event }).to_string()));
    }
    fn data(&self, bytes: bytes::Bytes) {
        // One length byte, the session id, then the output.
        let mut m = Vec::with_capacity(1 + self.id.len() + bytes.len());
        m.push(self.id.len() as u8);
        m.extend_from_slice(self.id.as_bytes());
        m.extend_from_slice(&bytes);
        let _ = self.out.send(Message::binary(m));
    }
}

async fn handle(core: Arc<Core>, out: Out, name: String, args: Value) -> Result<Value> {
    let bad = |_| AppError::invalid("bad test request");
    match name.as_str() {
        "open_session" => {
            let req: patchbay_core::core::OpenRequest = serde_json::from_value(args).map_err(bad)?;
            let sink = Arc::new(WsSink { out, id: req.session_id.clone() });
            core.open_session(req, sink)?;
            Ok(Value::Null)
        }
        "test_connection" => {
            let req: patchbay_core::core::TestRequest = serde_json::from_value(args).map_err(bad)?;
            let sink = Arc::new(WsSink { out, id: req.session_id.clone() });
            Ok(serde_json::to_value(core.test_connection(req, sink).await?).unwrap())
        }
        // Stands in for a drop on the window, which a headless browser cannot make.
        "test_drop" => {
            let paths = args["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
            let mut dropped = core.dropped(paths);
            dropped["at"] = args["at"].clone();
            let _ = out.send(Message::text(json!({ "emit": "dropped", "payload": dropped }).to_string()));
            Ok(Value::Null)
        }
        "write_session" => {
            let id = args["id"].as_str().unwrap_or_default().to_string();
            let data = args["data"].as_str().unwrap_or_default().as_bytes().to_vec();
            core.write(&id, data.into()).await?;
            Ok(Value::Null)
        }
        _ => rpc::call(&core, &name, args).await,
    }
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (home, port, token) = (PathBuf::from(&a[1]), a[2].clone(), a[3].clone());
    assert!(home.join(".patchbay-scratch").exists(), "refusing to run outside a scratch folder");
    let platform = Arc::new(Fake { home: home.clone(), clipboard: Mutex::default(), out: Mutex::default() });
    let paths = Paths { ssh_dir: home.join(".ssh"), data_dir: home.join("data"), downloads: home.join("Downloads"), home, system_known_hosts: vec![] };
    let agent = Agent { socket: a.get(4).map(PathBuf::from) };
    let core = Core::new(paths, Arc::new(MemoryStore::default()), agent, platform.clone()).expect("start core");
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await.expect("bind");
    println!("ready");
    while let Ok((tcp, _)) = listener.accept().await {
        let (core, platform, token) = (core.clone(), platform.clone(), token.clone());
        tokio::spawn(async move {
            let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else { return };
            let (mut tx, mut rx) = ws.split();
            // Any web page can try to open a local WebSocket, so the first message must prove itself.
            match rx.next().await {
                Some(Ok(Message::Text(t))) if t.as_str() == token => {}
                _ => return,
            }
            let (out, mut queue) = unbounded_channel::<Message>();
            *platform.out.lock().unwrap() = Some(out.clone());
            tokio::spawn(async move {
                while let Some(m) = queue.recv().await {
                    if tx.send(m).await.is_err() {
                        break;
                    }
                }
            });
            while let Some(Ok(m)) = rx.next().await {
                let Message::Text(t) = m else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                let (core, out) = (core.clone(), out.clone());
                tokio::spawn(async move {
                    let name = v["name"].as_str().unwrap_or_default().to_string();
                    let reply = match handle(core, out.clone(), name, v["args"].clone()).await {
                        Ok(r) => json!({ "id": v["id"], "ok": r }),
                        Err(e) => json!({ "id": v["id"], "error": e }),
                    };
                    let _ = out.send(Message::text(reply.to_string()));
                });
            }
            core.close_all().await;
        });
    }
}
