//! A scratch core, a recorder for what a session says, and helpers to wait for it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use patchbay_core::agent::Agent;
use patchbay_core::core::{Later, OpenRequest, Purpose, TerminalApp};
use patchbay_core::model::*;
use patchbay_core::secrets::{MemoryStore, secret_for_tests as secret};
use patchbay_core::session::prompt::{Answer, Prompts, Question};
use patchbay_core::session::x11::Display;
use patchbay_core::session::{Event, Sink};
use patchbay_core::{Core, Paths, Platform, Result};

/// Answers system dialogs with what the test put here, and keeps what it was asked.
#[derive(Default)]
pub struct Fake {
    pub yes: AtomicBool,
    pub asked: Mutex<Vec<String>>,
    pub save_to: Mutex<Option<PathBuf>>,
    pub display: Mutex<Option<Display>>,
}
impl Platform for Fake {
    fn pick_key_file(&self, _: &Path) -> Later<Option<PathBuf>> { Box::pin(async { None }) }
    fn save_file(&self, _: &str, _: &str) -> Later<Option<PathBuf>> {
        let p = self.save_to.lock().unwrap().clone();
        Box::pin(async move { p })
    }
    fn confirm(&self, title: &str, message: &str, _: &str) -> Later<bool> {
        self.asked.lock().unwrap().push(format!("{title}\n{message}"));
        let yes = self.yes.load(Ordering::Relaxed);
        Box::pin(async move { yes })
    }
    fn can_prove_owner(&self) -> bool { true }
    fn prove_owner(&self, reason: &str) -> Later<bool> { self.confirm("owner", reason, "") }
    fn discard(&self, paths: Vec<PathBuf>) -> Later<Result<()>> {
        self.asked.lock().unwrap().push(format!("bin {paths:?}"));
        Box::pin(async { Ok(()) })
    }
    fn edit_text(&self, path: &Path) -> Result<()> {
        *OPENED.lock().unwrap() = Some(path.to_path_buf());
        Ok(())
    }
    fn copy_text(&self, _: &str) -> Result<()> { Ok(()) }
    fn read_text(&self) -> Result<String> { Ok(String::new()) }
    fn share_text(&self, _: &str, _: (f64, f64)) -> Result<()> { Ok(()) }
    fn can_share(&self) -> bool { false }
    fn reveal(&self, _: &Path) -> Result<()> { Ok(()) }
    fn open_url(&self, _: &str) -> Result<()> { Ok(()) }
    fn terminals(&self) -> Vec<TerminalApp> { vec![TerminalApp { id: "t".into(), name: "Test".into() }] }
    fn open_in_terminal(&self, _: &str, launch: &Path) -> Result<()> {
        *OPENED.lock().unwrap() = Some(launch.to_path_buf());
        Ok(())
    }
    fn display(&self) -> Option<Display> { self.display.lock().unwrap().clone() }
    fn changed(&self) {}
}

pub static OPENED: Mutex<Option<PathBuf>> = Mutex::new(None);

pub type Script = Box<dyn FnMut(&Question) -> Answer + Send>;

pub struct Recorder {
    pub events: Mutex<Vec<Event>>,
    pub text: Mutex<Vec<u8>>,
    pub script: Mutex<Script>,
    pub prompts: Arc<Prompts>,
    /// Set false to stop acknowledging output, like a terminal that has frozen.
    pub ack: Mutex<Option<(Arc<Core>, String)>>,
}

impl Sink for Recorder {
    fn event(&self, e: Event) {
        if let Event::Prompt { id, question } = &e {
            let answer = (self.script.lock().unwrap())(question);
            self.prompts.answer(id, answer).ok().unwrap();
        }
        self.events.lock().unwrap().push(e);
    }
    fn data(&self, b: Bytes) {
        self.text.lock().unwrap().extend_from_slice(&b);
        if let Some((core, id)) = &*self.ack.lock().unwrap() {
            core.drawn(id, b.len());
        }
    }
}

pub struct Lab {
    pub core: Arc<Core>,
    pub os: Arc<Fake>,
    pub _dir: tempfile::TempDir,
}

pub fn keys_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e/.run/ssh")
}

pub fn lab_with(agent: Agent) -> Lab {
    let d = tempfile::tempdir().unwrap();
    let ssh = d.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    for f in std::fs::read_dir(keys_dir()).expect("run e2e/sshd/up.sh first").flatten() {
        std::fs::copy(f.path(), ssh.join(f.file_name())).unwrap();
    }
    let os = Arc::new(Fake::default());
    // With a space in it, as where the app keeps its data.
    let paths = Paths { home: d.path().into(), ssh_dir: ssh, data_dir: d.path().join("Application Support"), downloads: d.path().join("Downloads"), system_known_hosts: vec![] };
    let core = Core::new(paths, Arc::new(MemoryStore::default()), agent, os.clone()).unwrap();
    core.rescan_keys().unwrap();
    Lab { core, os, _dir: d }
}

pub fn lab() -> Lab {
    lab_with(Agent::default())
}

impl Lab {
    pub fn key(&self, name: &str) -> Option<String> {
        self.core.store.read(|db| db.keys.iter().find(|k| k.name == name).map(|k| k.id.clone()))
    }

    pub fn profile(&self, port: u16, key: Option<&str>) -> Profile {
        Profile {
            protocol: Protocol::Ssh,
            line: Line::default(),
            encryption: Encryption::default(),
            id: new_id(),
            name: "Direct".into(),
            hostname: "127.0.0.1".into(),
            port,
            username: "tester".into(),
            auth: if key.is_some() { AuthMethod::Key } else { AuthMethod::Password },
            key_id: key.map(|k| self.key(k).expect("test key")),
            jumps: vec![],
            advanced: Advanced { connect_timeout_secs: 8, ..Default::default() },
            proxy_command: String::new(),
            has_saved_password: false,
            has_saved_sudo: false,
            last_address: None,
            users: vec![],
        }
    }

    pub fn host(&self, p: Profile) -> Host {
        let h: Host = serde_json::from_value(serde_json::json!({ "name": format!("box {}", new_id()), "profiles": [p] })).unwrap();
        self.core.save_host(h, Default::default()).unwrap()
    }

    pub fn open(&self, h: &Host, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        self.open_with(h, None, true, script)
    }

    pub fn open_with(&self, h: &Host, key_id: Option<String>, ack: bool, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        let req = OpenRequest { host_id: h.id.clone(), key_id, cols: 100, rows: 30, ..Default::default() };
        self.request(req, ack, script)
    }

    /// Opens a session for one of the other purposes, sharing a live connection if there is one.
    pub fn purpose(&self, h: &Host, purpose: Purpose, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        self.request(OpenRequest { host_id: h.id.clone(), purpose, share: true, cols: 100, rows: 30, ..Default::default() }, true, script)
    }

    pub fn request(&self, mut req: OpenRequest, ack: bool, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        let id = new_id();
        let rec = Arc::new(Recorder {
            events: Mutex::default(),
            text: Mutex::default(),
            script: Mutex::new(Box::new(script)),
            prompts: self.core.prompts.clone(),
            ack: Mutex::new(ack.then(|| (self.core.clone(), id.clone()))),
        });
        req.session_id = id.clone();
        self.core.open_session(req, rec.clone()).unwrap();
        Live { core: self.core.clone(), id, rec }
    }

    pub fn known_hosts(&self) -> String {
        std::fs::read_to_string(&self.core.known.user_file).unwrap_or_default()
    }
}

pub struct Live {
    pub core: Arc<Core>,
    pub id: String,
    pub rec: Arc<Recorder>,
}

impl Live {
    pub async fn until<T>(&self, what: &str, mut f: impl FnMut(&[Event], &str) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            {
                let ev = self.rec.events.lock().unwrap();
                let text = String::from_utf8_lossy(&self.rec.text.lock().unwrap()).into_owned();
                if let Some(t) = f(&ev, &text) {
                    return t;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "waiting for {what}\nevents: {ev:?}\ntext: {}", &text[text.len().saturating_sub(800)..]);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn connected(&self) -> patchbay_core::session::ConnectionInfo {
        self.until("connected", |e, _| {
            e.iter().find_map(|e| match e {
                Event::Connected { info } => Some(info.clone()),
                Event::Failed { error, .. } => panic!("failed: {error:?}"),
                _ => None,
            })
        })
        .await
    }

    pub async fn failed(&self) -> patchbay_core::AppError {
        self.until("failure", |e, _| e.iter().find_map(|e| if let Event::Failed { error, .. } = e { Some(error.clone()) } else { None })).await
    }

    pub async fn closed(&self) -> (Option<u32>, bool) {
        self.until("close", |e, _| e.iter().find_map(|e| if let Event::Closed { exit_status, by_user } = e { Some((*exit_status, *by_user)) } else { None })).await
    }

    pub async fn type_in(&self, s: &str) {
        self.core.write(&self.id, Bytes::copy_from_slice(s.as_bytes())).await.unwrap();
    }

    pub async fn sees(&self, s: &str) {
        self.until(&format!("text {s:?}"), |_, t| t.contains(s).then_some(())).await;
    }

    pub fn questions(&self) -> Vec<Question> {
        self.rec.events.lock().unwrap().iter().filter_map(|e| if let Event::Prompt { question, .. } = e { Some(question.clone()) } else { None }).collect()
    }
}

pub fn trust(_: &Question) -> Answer {
    Answer::Trust
}

/// Trusts the server, then answers with these secrets in turn.
pub fn then_type(answers: &[&str], remember: bool) -> impl FnMut(&Question) -> Answer + Send + 'static {
    let mut left: Vec<String> = answers.iter().rev().map(|s| s.to_string()).collect();
    move |q| match q {
        Question::HostKey { .. } => Answer::Trust,
        Question::Interactive { .. } => Answer::Interactive { values: vec![secret(&left.pop().expect("one question too many"))], remember },
        _ => Answer::Secret { value: secret(&left.pop().expect("one question too many")), remember },
    }
}

pub const PASS: &str = "correct horse";
