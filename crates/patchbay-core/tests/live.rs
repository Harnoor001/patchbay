//! Real connections to the throwaway server in `e2e/sshd`. Start it with `e2e/sshd/up.sh`, then:
//! `cargo test -p patchbay-core --test live -- --ignored`

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use patchbay_core::agent::Agent;
use patchbay_core::core::{Later, OpenRequest, TerminalApp, TestRequest};
use patchbay_core::model::*;
use patchbay_core::secrets::{MemoryStore, password_account, secret_for_tests as secret};
use patchbay_core::session::prompt::{Answer, Prompts, Question};
use patchbay_core::session::{Event, Sink};
use patchbay_core::{Code, Core, Paths, Platform, Result};

struct NoPlatform;
impl Platform for NoPlatform {
    fn pick_key_file(&self, _: &Path) -> Later<Option<PathBuf>> { Box::pin(async { None }) }
    fn save_file(&self, _: &str) -> Later<Option<PathBuf>> { Box::pin(async { None }) }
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
    fn changed(&self) {}
}

static OPENED: Mutex<Option<PathBuf>> = Mutex::new(None);

type Script = Box<dyn FnMut(&Question) -> Answer + Send>;

struct Recorder {
    events: Mutex<Vec<Event>>,
    text: Mutex<Vec<u8>>,
    script: Mutex<Script>,
    prompts: Arc<Prompts>,
    /// Set false to stop acknowledging output, like a terminal that has frozen.
    ack: Mutex<Option<(Arc<Core>, String)>>,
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

struct Lab {
    core: Arc<Core>,
    _dir: tempfile::TempDir,
}

fn keys_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e/.run/ssh")
}

fn lab_with(agent: Agent) -> Lab {
    let d = tempfile::tempdir().unwrap();
    let ssh = d.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    for f in std::fs::read_dir(keys_dir()).expect("run e2e/sshd/up.sh first").flatten() {
        std::fs::copy(f.path(), ssh.join(f.file_name())).unwrap();
    }
    let paths = Paths { home: d.path().into(), ssh_dir: ssh, data_dir: d.path().join("data"), system_known_hosts: vec![] };
    let core = Core::new(paths, Arc::new(MemoryStore::default()), agent, Arc::new(NoPlatform)).unwrap();
    core.rescan_keys().unwrap();
    Lab { core, _dir: d }
}

fn lab() -> Lab {
    lab_with(Agent::default())
}

impl Lab {
    fn key(&self, name: &str) -> Option<String> {
        self.core.store.read(|db| db.keys.iter().find(|k| k.name == name).map(|k| k.id.clone()))
    }

    fn profile(&self, port: u16, key: Option<&str>) -> Profile {
        Profile {
            id: new_id(),
            name: "Direct".into(),
            hostname: "127.0.0.1".into(),
            port,
            username: "tester".into(),
            auth: if key.is_some() { AuthMethod::Key } else { AuthMethod::Password },
            key_id: key.map(|k| self.key(k).expect("test key")),
            jumps: vec![],
            advanced: Advanced { connect_timeout_secs: 8, ..Default::default() },
            has_saved_password: false,
        }
    }

    fn host(&self, p: Profile) -> Host {
        let h: Host = serde_json::from_value(serde_json::json!({ "name": format!("box {}", new_id()), "profiles": [p] })).unwrap();
        self.core.save_host(h, Default::default()).unwrap()
    }

    fn open(&self, h: &Host, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        self.open_with(h, None, true, script)
    }

    fn open_with(&self, h: &Host, key_id: Option<String>, ack: bool, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
        let id = new_id();
        let rec = Arc::new(Recorder {
            events: Mutex::default(),
            text: Mutex::default(),
            script: Mutex::new(Box::new(script)),
            prompts: self.core.prompts.clone(),
            ack: Mutex::new(ack.then(|| (self.core.clone(), id.clone()))),
        });
        let req = OpenRequest { session_id: id.clone(), host_id: h.id.clone(), profile_id: None, key_id, cols: 100, rows: 30 };
        self.core.open_session(req, rec.clone()).unwrap();
        Live { core: self.core.clone(), id, rec }
    }

    fn known_hosts(&self) -> String {
        std::fs::read_to_string(&self.core.known.user_file).unwrap_or_default()
    }
}

struct Live {
    core: Arc<Core>,
    id: String,
    rec: Arc<Recorder>,
}

impl Live {
    async fn until<T>(&self, what: &str, mut f: impl FnMut(&[Event], &str) -> Option<T>) -> T {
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

    async fn connected(&self) -> patchbay_core::session::ConnectionInfo {
        self.until("connected", |e, _| {
            e.iter().find_map(|e| match e {
                Event::Connected { info } => Some(info.clone()),
                Event::Failed { error, .. } => panic!("failed: {error:?}"),
                _ => None,
            })
        })
        .await
    }

    async fn failed(&self) -> patchbay_core::AppError {
        self.until("failure", |e, _| e.iter().find_map(|e| if let Event::Failed { error, .. } = e { Some(error.clone()) } else { None })).await
    }

    async fn closed(&self) -> (Option<u32>, bool) {
        self.until("close", |e, _| e.iter().find_map(|e| if let Event::Closed { exit_status, by_user } = e { Some((*exit_status, *by_user)) } else { None })).await
    }

    async fn type_in(&self, s: &str) {
        self.core.write(&self.id, Bytes::copy_from_slice(s.as_bytes())).await.unwrap();
    }

    async fn sees(&self, s: &str) {
        self.until(&format!("text {s:?}"), |_, t| t.contains(s).then_some(())).await;
    }

    fn questions(&self) -> Vec<Question> {
        self.rec.events.lock().unwrap().iter().filter_map(|e| if let Event::Prompt { question, .. } = e { Some(question.clone()) } else { None }).collect()
    }
}

fn trust(_: &Question) -> Answer {
    Answer::Trust
}

/// Trusts the server, then answers with these secrets in turn.
fn then_type(answers: &[&str], remember: bool) -> impl FnMut(&Question) -> Answer + Send + 'static {
    let mut left: Vec<String> = answers.iter().rev().map(|s| s.to_string()).collect();
    move |q| match q {
        Question::HostKey { .. } => Answer::Trust,
        Question::Interactive { .. } => Answer::Interactive { values: vec![secret(&left.pop().expect("one question too many"))], remember },
        _ => Answer::Secret { value: secret(&left.pop().expect("one question too many")), remember },
    }
}

const PASS: &str = "correct horse";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn every_key_type_opens_a_real_terminal() {
    let l = lab();
    for k in ["id_ed25519", "team_rsa", "lab_ecdsa", "old_pem"] {
        let s = l.open(&l.host(l.profile(2201, Some(k))), trust);
        let info = s.connected().await;
        assert_eq!(info.signed_in_with, format!("key {k}"));
        assert!(info.server_version.starts_with("SSH-2.0-OpenSSH"));
        s.type_in("echo \"$(whoami) on $(tty) $(stty size) $TERM\"\n").await;
        s.sees("tester on /dev/pts/").await;
        s.sees("30 100 xterm-256color").await;
        assert!(s.rec.events.lock().unwrap().iter().any(|e| matches!(e, Event::Banner { text } if text.contains("Authorised"))));
        s.type_in("exit 7\n").await;
        assert_eq!(s.closed().await, (Some(7), false));
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn host_keys_are_asked_about_once_then_remembered() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.open(&h, trust);
    s.connected().await;
    assert!(matches!(&s.questions()[..], [Question::HostKey { status: "unknown", algorithm, .. }] if algorithm == "ssh-ed25519"));
    // The system's own ssh now trusts it too.
    let f = l.core.known.user_file.display().to_string();
    let found = Command::new("ssh-keygen").args(["-F", "[127.0.0.1]:2201", "-f", &f]).output().unwrap();
    assert!(found.status.success());
    let s2 = l.open(&h, |_| panic!("asked again"));
    s2.connected().await;

    // Port 2205 has only an RSA key: saved and recognised as well.
    let r = l.host(l.profile(2205, Some("id_ed25519")));
    l.open(&r, trust).connected().await;
    l.open(&r, |_| panic!("asked again")).connected().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn untrusted_servers_get_nothing() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.open(&h, |_| Answer::Cancel);
    assert_eq!(s.failed().await.code, Code::HostKeyRejected);
    assert_eq!(l.known_hosts(), "");
    let once = l.open(&h, |_| Answer::TrustOnce);
    once.connected().await;
    assert_eq!(l.known_hosts(), "");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_changed_host_key_is_loud() {
    let l = lab();
    l.open(&l.host(l.profile(2201, Some("id_ed25519"))), trust).connected().await;
    // Pretend the machine on 2204 used to have 2201's key.
    let swapped = l.known_hosts().replace(":2201", ":2204") + &l.known_hosts();
    std::fs::write(&l.core.known.user_file, &swapped).unwrap();
    let h = l.host(l.profile(2204, None));
    let s = l.open(&h, |_| Answer::Cancel);
    let e = s.failed().await;
    assert_eq!(e.code, Code::HostKeyRejected);
    assert!(e.message.contains("identity has changed"));
    match &s.questions()[..] {
        [Question::HostKey { status: "changed", known, fingerprint, .. }] => {
            assert_eq!(known.len(), 1);
            assert_ne!(&known[0].fingerprint, fingerprint);
        }
        q => panic!("{q:?}"),
    }
    assert_eq!(l.known_hosts(), swapped, "refusing must not change the file");
    // Accepting replaces that one entry and nothing else.
    l.open(&h, then_type(&[PASS], false)).connected().await;
    assert!(l.known_hosts().contains(":2201"));
    l.open(&h, then_type(&[PASS], false)).connected().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn passphrases_are_asked_checked_and_saved() {
    let l = lab();
    for k in ["locked_ed25519", "old_pem_locked"] {
        let h = l.host(l.profile(2201, Some(k)));
        let s = l.open(&h, then_type(&["wrong", "open sesame"], true));
        s.connected().await;
        let q = s.questions();
        assert!(matches!(&q[q.len() - 1], Question::Passphrase { reason: Some(r), .. } if r.contains("does not unlock")));
        assert!(l.core.key(&l.key(k).unwrap()).unwrap().has_saved_passphrase);
        l.open(&h, |_| panic!("asked again")).connected().await;
        l.core.forget_passphrase(&l.key(k).unwrap()).unwrap();
        let s = l.open(&h, |_| Answer::Cancel);
        assert_eq!(s.failed().await.code, Code::Cancelled);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn passwords_are_asked_retried_and_saved() {
    let l = lab();
    for port in [2201, 2202] {
        let h = l.host(l.profile(port, None));
        let s = l.open(&h, then_type(&["nope", PASS], true));
        assert_eq!(s.connected().await.signed_in_with, "password");
        let saved = l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).unwrap().profiles[0].has_saved_password);
        assert!(saved, "port {port}");
        assert!(l.core.secrets.get(&password_account(&h.id, &h.profiles[0].id)).unwrap().is_some());
        l.open(&h, move |_| panic!("asked again on {port}")).connected().await;
        // The password is in the keychain only, never in the saved file.
        let file = std::fs::read_to_string(l.core.paths.data_dir.join("patchbay.json")).unwrap();
        assert!(!file.contains(PASS) && !file.contains("nope"));
        // Deleting the host deletes the password.
        l.core.delete_host(&h.id).unwrap();
        assert!(l.core.secrets.get(&password_account(&h.id, &h.profiles[0].id)).unwrap().is_none());
    }
    let s = l.open(&l.host(l.profile(2201, None)), then_type(&["a", "b", "c"], true));
    let e = s.failed().await;
    assert_eq!(e.code, Code::AuthFailed);
    assert!(!format!("{e:?}").contains("\"a\""));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn key_and_password_together() {
    let l = lab();
    let s = l.open(&l.host(l.profile(2203, Some("id_ed25519"))), then_type(&[PASS], false));
    assert_eq!(s.connected().await.signed_in_with, "key id_ed25519, then password");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn refused_keys_are_explained() {
    let l = lab();
    let s = l.open(&l.host(l.profile(2206, Some("stranger"))), trust);
    let e = s.failed().await;
    assert_eq!(e.code, Code::AuthFailed);
    assert!(e.message.contains("did not accept the key \u{201c}stranger\u{201d}"), "{e:?}");
    assert!(e.hint.unwrap().contains("authorized_keys"));
    // Where passwords are allowed, one is offered instead, with the reason.
    let s = l.open(&l.host(l.profile(2201, Some("stranger"))), then_type(&[PASS], false));
    s.connected().await;
    assert!(matches!(&s.questions()[1], Question::Password { reason: Some(r), .. } if r.contains("stranger")));
    // Password chosen, but the server only takes keys.
    let e = l.open(&l.host(l.profile(2206, None)), trust).failed().await;
    assert!(e.message.contains("does not accept passwords"), "{e:?}");
    // One key swapped for another, for this connection only.
    let h = l.host(l.profile(2206, Some("stranger")));
    l.open_with(&h, l.key("team_rsa"), true, trust).connected().await;
    assert_eq!(l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).unwrap().profiles[0].key_id.clone()), l.key("stranger"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn jump_hosts() {
    let l = lab();
    let gate = l.host(l.profile(2201, Some("id_ed25519")));
    // 2299 listens only inside the server, so reaching it proves the jump.
    let mut inner = l.profile(2299, Some("lab_ecdsa"));
    inner.jumps = vec![Jump::Host { host_id: gate.id.clone(), profile_id: None }];
    let inner = l.host(inner);
    let s = l.open(&inner, trust);
    let info = s.connected().await;
    assert_eq!((info.hops, info.signed_in_with.as_str()), (2, "key lab_ecdsa"));
    assert_eq!(s.questions().len(), 2, "each machine's key is checked");
    s.type_in("echo $SSH_CONNECTION\n").await;
    s.sees(" 2299").await;

    let mut by_address = l.profile(2299, Some("id_ed25519"));
    by_address.jumps = vec![Jump::Address { hostname: "127.0.0.1".into(), port: 2201, username: Some("tester".into()) }];
    l.open(&l.host(by_address), trust).connected().await;

    let mut dead_end = l.profile(2298, Some("id_ed25519"));
    dead_end.jumps = vec![Jump::Host { host_id: gate.id.clone(), profile_id: None }];
    assert_eq!(l.open(&l.host(dead_end), trust).failed().await.code, Code::JumpFailed);

    // Loops are refused when saving, and a jump host in use cannot be deleted.
    let mut loopy = gate.clone();
    loopy.profiles[0].jumps = vec![Jump::Host { host_id: inner.id.clone(), profile_id: None }];
    assert!(l.core.save_host(loopy, Default::default()).unwrap_err().message.contains("circle"));
    assert!(l.core.delete_host(&gate.id).is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn unreachable_places_are_explained() {
    let l = lab();
    let go = |mut p: Profile, host: &str, secs| {
        p.hostname = host.into();
        p.advanced.connect_timeout_secs = secs;
        l.open(&l.host(p), trust)
    };
    let refused = go(l.profile(2210, None), "127.0.0.1", 3);
    let lost = go(l.profile(22, None), "no-such-host.invalid", 5);
    let slow = go(l.profile(22, None), "192.0.2.1", 3);
    // Something that is not SSH.
    let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = web.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let mut held = vec![];
        while let Ok((mut s, _)) = web.accept().await {
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            held.push(s);
        }
    });
    let wrong = go(l.profile(port, None), "127.0.0.1", 3);
    assert_eq!(refused.failed().await.code, Code::Refused);
    assert_eq!(lost.failed().await.code, Code::Dns);
    assert!(matches!(slow.failed().await.code, Code::Timeout | Code::Unreachable));
    let e = wrong.failed().await;
    assert!(matches!(e.code, Code::NotSsh | Code::Timeout), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn resizing_signals_and_unicode() {
    let l = lab();
    let s = l.open(&l.host(l.profile(2201, Some("id_ed25519"))), trust);
    s.connected().await;
    l.core.resize(&s.id, 132, 50);
    s.type_in("stty size; printf 'h\\303\\251llo \\360\\237\\224\\221\\n'\n").await;
    s.sees("50 132").await;
    s.sees("héllo 🔑").await;
    s.type_in("sleep 60; echo not-this\n").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.type_in("\u{3}").await;
    s.type_in("echo after-$((1+1))\n").await;
    s.sees("after-2").await;
    s.type_in("tput colors; vi -c ':q'; echo vi-$((2+2))\n").await;
    s.sees("256").await;
    s.sees("vi-4").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn many_sessions_at_once_stay_separate() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    l.open(&h, trust).connected().await;
    let all: Vec<Live> = (0..8).map(|_| l.open(&h, |_| panic!("already trusted"))).collect();
    for (i, s) in all.iter().enumerate() {
        s.connected().await;
        s.type_in(&format!("echo session-{i}-$((40+2))\n")).await;
    }
    for (i, s) in all.iter().enumerate() {
        s.sees(&format!("session-{i}-42")).await;
        let other = format!("session-{}-42", (i + 1) % 8);
        assert!(!String::from_utf8_lossy(&s.rec.text.lock().unwrap()).contains(&other));
    }
    assert_eq!(l.core.open_sessions(), 9);
    l.core.close_all().await;
    assert_eq!(l.core.open_sessions(), 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_flood_is_held_back_and_ctrl_c_still_works() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.open_with(&h, None, false, trust);
    s.connected().await;
    s.type_in("yes flood\n").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let a = s.rec.text.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let b = s.rec.text.lock().unwrap().len();
    assert_eq!(a, b, "output must stop while nothing is being drawn");
    assert!(a < 4 * 1024 * 1024, "held {a} bytes");
    // The terminal catches up, and the interrupt gets through.
    *s.rec.ack.lock().unwrap() = Some((l.core.clone(), s.id.clone()));
    s.type_in("\u{3}").await;
    l.core.drawn(&s.id, a);
    s.type_in("echo calm-$((3+3))\n").await;
    s.sees("calm-6").await;

    // Everything arrives when it is being drawn.
    s.type_in("head -c 20000000 /dev/zero | tr '\\0' x | fold -w 100 | md5sum; head -c 20000000 /dev/zero | tr '\\0' z; echo; echo all-$((4+4))\n").await;
    s.sees("all-8").await;
    let z = s.rec.text.lock().unwrap().iter().filter(|c| **c == b'z').count();
    assert!(z >= 20_000_000, "{z}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn disconnecting_losing_and_reconnecting() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.open(&h, trust);
    s.connected().await;
    s.type_in("echo pid-$$-\n").await;
    let pid = s.until("pid", |_, t| {
        t.split("pid-").skip(1).filter_map(|x| x.split_once('-')).map(|x| x.0.to_string()).find(|x| x.parse::<u32>().is_ok())
    }).await;
    l.core.close_session(&s.id);
    assert_eq!(s.closed().await, (None, true));
    // Nothing is left running on the server.
    let s2 = l.open(&h, trust);
    s2.connected().await;
    s2.type_in(&format!("sleep 0.5; kill -0 {pid} 2>/dev/null && echo still-$((1)) || echo gone-$((1))\n")).await;
    s2.sees("gone-1").await;
    // The server side of this connection dies.
    s2.type_in("kill -9 $PPID\n").await;
    let e = s2.failed().await;
    assert_eq!(e.code, Code::ConnectionLost);
    l.open(&h, trust).connected().await;

    let (history, last) = l.core.store.read(|db| (db.history.clone(), db.hosts[0].last_connected_at));
    assert_eq!(history.len(), 3);
    assert!(history[1].message.is_some() && history[1].ended_at.is_some());
    assert!(last.is_some());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn closing_while_connecting() {
    let l = lab();
    let mut p = l.profile(22, None);
    p.hostname = "192.0.2.1".into();
    let s = l.open(&l.host(p), trust);
    tokio::time::sleep(Duration::from_millis(100)).await;
    l.core.close_session(&s.id);
    assert_eq!(s.failed().await.code, Code::Cancelled);
    assert!(l.core.store.read(|db| db.history.is_empty()), "a cancelled attempt is not a failure");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn startup_command_and_environment() {
    let l = lab();
    let mut p = l.profile(2201, Some("id_ed25519"));
    p.advanced.env = vec![EnvVar { name: "PATCHBAY_TEST".into(), value: "a b; $(id)".into() }];
    p.advanced.startup_command = "cd /tmp && echo \"[$PWD|$PATCHBAY_TEST]\"".into();
    let s = l.open(&l.host(p), trust);
    s.connected().await;
    s.sees("[/tmp|a b; $(id)]").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn the_agent() {
    let d = tempfile::tempdir().unwrap();
    let sock = d.path().join("a");
    let mut agent = Command::new("ssh-agent").args(["-D", "-a", sock.to_str().unwrap()]).stdout(std::process::Stdio::null()).spawn().unwrap();
    for _ in 0..100 {
        if sock.exists() { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let l = lab_with(Agent { socket: Some(sock.clone()) });
    let mut p = l.profile(2206, None);
    p.auth = AuthMethod::Agent;
    let h = l.host(p);
    assert!(l.open(&h, trust).failed().await.message.contains("holds no keys"));

    // Loaded by us, seen by ssh-add.
    let k = l.core.key(&l.key("locked_ed25519").unwrap()).unwrap();
    assert!(l.core.unlock_key(&k, None).await.is_err());
    let key = l.core.unlock_key(&k, Some(secret("open sesame"))).await.unwrap();
    l.core.agent.add(&key).await.unwrap();
    let list = Command::new("ssh-add").arg("-l").env("SSH_AUTH_SOCK", &sock).output().unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains(k.fingerprint.as_ref().unwrap()));

    assert!(l.open(&h, trust).connected().await.signed_in_with.contains("agent"));
    // A locked key file needs no passphrase while the agent holds it.
    let s = l.open(&l.host(l.profile(2206, Some("locked_ed25519"))), |_| panic!("asked for a passphrase"));
    assert_eq!(s.connected().await.signed_in_with, "key locked_ed25519 (from the agent)");
    // RSA through the agent as well.
    let rsa = l.core.key(&l.key("team_rsa").unwrap()).unwrap();
    l.core.agent.add(&l.core.unlock_key(&rsa, None).await.unwrap()).await.unwrap();
    l.open(&l.host(l.profile(2206, Some("team_rsa"))), trust).connected().await;
    agent.kill().unwrap();
    agent.wait().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn testing_before_saving() {
    let l = lab();
    let rec = |script: Script| Arc::new(Recorder { events: Mutex::default(), text: Mutex::default(), script: Mutex::new(script), prompts: l.core.prompts.clone(), ack: Mutex::new(None) });
    let mut p = l.profile(2201, None);
    p.id = String::new();
    let req = |profile: &Profile, pw: &str| TestRequest { session_id: new_id(), profile: profile.clone(), host_id: None, password: Some(secret(pw)) };
    let info = l.core.test_connection(req(&p, PASS), rec(Box::new(trust))).await.unwrap();
    assert_eq!(info.signed_in_with, "password");
    assert!(l.core.store.read(|db| db.hosts.is_empty() && db.history.is_empty()));
    let bad = rec(Box::new(|q| if matches!(q, Question::HostKey { .. }) { Answer::Trust } else { Answer::Cancel }));
    assert_eq!(l.core.test_connection(req(&p, "wrong"), bad.clone()).await.unwrap_err().code, Code::Cancelled);
    assert!(bad.events.lock().unwrap().iter().any(|e| matches!(e, Event::Prompt { question: Question::Password { can_save: false, .. }, .. })));
    p.hostname = "-oProxyCommand=touch /tmp/x".into();
    assert_eq!(l.core.test_connection(req(&p, "x"), rec(Box::new(trust))).await.unwrap_err().code, Code::Invalid);
}

/// What iTerm or Terminal would run, run here by the same `/bin/sh`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn another_terminal_app_reaches_the_same_place() {
    let l = lab();
    let gate = l.host(l.profile(2201, Some("id_ed25519")));
    let mut p = l.profile(2299, Some("lab_ecdsa"));
    p.jumps = vec![Jump::Host { host_id: gate.id.clone(), profile_id: None }];
    p.advanced.env = vec![EnvVar { name: "PATCHBAY_TEST".into(), value: "100% \"$(id)\" \\ ok".into() }, EnvVar { name: "PATCHBAY_TWO".into(), value: "second".into() }];
    p.advanced.startup_command = "echo \"[$PATCHBAY_TEST|$PATCHBAY_TWO|$SSH_CONNECTION]\"\nexit 5".into();
    let h = l.host(p);
    // Trust both servers first. The other terminal shares the same known_hosts.
    l.open(&h, trust).connected().await;
    assert_eq!(l.core.open_external("t", &h.id, None, None).unwrap(), "Test");
    let launch = OPENED.lock().unwrap().clone().unwrap();
    let text = std::fs::read_to_string(&launch).unwrap() + &std::fs::read_to_string(launch.with_extension("conf")).unwrap();
    assert!(!text.contains("PRIVATE"));
    let out = tokio::time::timeout(Duration::from_secs(20), tokio::process::Command::new("/bin/sh").arg(&launch).env("TERM", "xterm").stdin(std::process::Stdio::null()).output())
        .await
        .unwrap()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("[100% \"$(id)\" \\ ok|second|"), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(said.contains(" 2299]"), "{said}");
    assert_eq!(out.status.code(), Some(5));
    let mut odd = l.profile(2201, Some("id_ed25519"));
    odd.advanced.env = vec![EnvVar { name: "PATCHBAY_X".into(), value: "${HOME}".into() }];
    assert!(l.core.open_external("t", &l.host(odd).id, None, None).is_err(), "ssh would expand this one");
    assert!(l.core.open_external("not-installed", &h.id, None, None).is_err());
}
