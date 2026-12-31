//! FTP against the servers in `e2e/sshd`. What really happened there is looked up over SSH.
//! `cargo test -p patchbay-core --test ftp -- --ignored`

mod common;

use std::sync::Arc;

use common::*;
use patchbay_core::core::{OpenRequest, Purpose, TestRequest};
use patchbay_core::model::*;
use patchbay_core::secrets::{password_account, secret_for_tests as secret};
use patchbay_core::session::Event;
use patchbay_core::session::files::{Kind, Listing, State, Transfer};
use patchbay_core::session::here::shown;
use patchbay_core::session::prompt::{Answer, Question};
use patchbay_core::{AppError, Code, rpc};
use serde_json::{Value, json};

/// vsftpd plain, with TLS, and with TLS from the start. Then ProFTPD with TLS, and ProFTPD plain,
/// which lets two connections in and no more.
const PLAIN: (u16, Encryption) = (2302, Encryption::Off);
const TLS: (u16, Encryption) = (2303, Encryption::Tls);
const PRO: (u16, Encryption) = (2306, Encryption::Tls);
const TWO: (u16, Encryption) = (2307, Encryption::Off);
const START: (u16, Encryption) = (2308, Encryption::FromTheStart);

fn ftp(l: &Lab, (port, encryption): (u16, Encryption)) -> Profile {
    Profile { protocol: Protocol::Ftp, encryption, ..l.profile(port, None) }
}

/// A host whose password is saved.
fn saved(l: &Lab, at: (u16, Encryption)) -> Host {
    let h = l.host(ftp(l, at));
    l.core.secrets.set(&password_account(&h.id, &h.profiles[0].id), PASS).unwrap();
    l.core.edit_host(&h.id, |h| {
        h.profiles[0].has_saved_password = true;
        Ok(())
    })
    .unwrap()
}

/// Says yes to certificates, and to nothing else.
fn vouch(q: &Question) -> Answer {
    match q {
        Question::Certificate { .. } | Question::HostKey { .. } => Answer::Trust,
        q => panic!("asked {q:?}"),
    }
}

fn silent(q: &Question) -> Answer {
    panic!("asked {q:?}")
}

fn files(l: &Lab, h: &Host) -> Live {
    l.purpose(h, Purpose::Files, vouch)
}

fn here(l: &Lab) -> Live {
    l.request(OpenRequest { purpose: Purpose::Files, cols: 80, rows: 24, ..Default::default() }, true, silent)
}

async fn run(l: &Lab, h: &Host, command: &str) -> String {
    let s = l.purpose(h, Purpose::Run { command: command.into() }, trust);
    s.closed().await;
    String::from_utf8_lossy(&s.rec.text.lock().unwrap()).into_owned()
}

async fn ended(s: &Live, id: &str) -> Transfer {
    s.until("the copy to end", |e, _| {
        e.iter().rev().find_map(|e| match e {
            Event::Transfer { transfer } if transfer.id == id && !matches!(transfer.state, State::Counting | State::Running) => Some(transfer.clone()),
            _ => None,
        })
    })
    .await
}

async fn call(l: &Lab, what: &str, args: Value) -> Result<Value, AppError> {
    rpc::call(&l.core, what, args).await
}

/// Copies the way the window does it.
async fn copy(l: &Lab, from: &Live, to: &Live, paths: &[&str], dir: &str, how: &str) -> Transfer {
    let r = call(l, "files_copy", json!({ "id": from.id, "to": to.id, "paths": paths, "dir": dir, "onConflict": how })).await.unwrap();
    ended(to, r["transfer"].as_str().unwrap_or_else(|| panic!("{r}"))).await
}

fn open_files(l: &Lab, s: &Live) -> Arc<patchbay_core::session::files::Files> {
    l.core.session_files(&s.id).unwrap()
}

async fn list(l: &Lab, s: &Live, dir: &str) -> Listing {
    open_files(l, s).list(Some(dir)).await.unwrap_or_else(|e| panic!("{dir}: {e:?}"))
}

/// Tests take turns with the server that lets only two connections in.
static ONE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A folder in the home of the test user, which FTP and SSH share.
fn scratch() -> String {
    format!("/home/tester/ftp-{}", &new_id()[..8])
}

const SUMS: &str = "find . -type f | LC_ALL=C sort | xargs -d '\\n' md5sum; find . -type d | LC_ALL=C sort";

/// The whole way there and back on every kind of server.
async fn there_and_back(at: (u16, Encryption)) {
    let l = lab();
    let ssh = l.host(l.profile(2201, Some("id_ed25519")));
    let h = saved(&l, at);
    let (s, mac) = (files(&l, &h), here(&l));
    let info = s.connected().await;
    mac.connected().await;
    let name = at.0;
    assert_eq!((info.signed_in_with.as_str(), info.address.as_deref(), info.cipher.is_empty()), ("password", Some("127.0.0.1"), at.1 == Encryption::Off), "{name}");
    let dir = scratch();
    let listing = open_files(&l, &s).list(None).await.unwrap();
    assert_eq!(listing.path, "/home/tester");

    // Awkward names, sizes and links, made on the server.
    let make = format!(
        "mkdir -p {dir}/src/'a folder'/deep && cd {dir}/src && printf hello > plain.txt && chmod 640 plain.txt && touch -d '2024-02-03 04:05:06' plain.txt \
         && : > .hidden && printf y > ' leading' && printf z > 'ünï [1]*.txt' && printf q > \"it's \\\"quoted\\\"\" && head -c 3000000 /dev/urandom > big.bin \
         && printf d > 'a folder/deep/d' && printf t > -dash && for i in $(seq 40); do echo $i > \"a folder/n$i\"; done \
         && cd .. && mkdir links && cd links && printf file > file && mkdir box && printf in > box/inside && ln -s file to-file && ln -s box to-box && ln -s ../src/plain.txt far-file && ln -s ../src far-box && ln -s nowhere lost"
    );
    assert_eq!(run(&l, &ssh, &make).await, "", "{name}");

    let found = list(&l, &s, &format!("{dir}/src")).await;
    let get = |n: &str| found.entries.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("{name}: no {n} in {:?}", found.entries));
    assert_eq!(found.entries.len(), 8, "{name}: {:?}", found.entries);
    let plain = get("plain.txt");
    assert_eq!((plain.kind, plain.size, plain.mode.as_str(), plain.link), (Kind::File, 5, "rw-r-----", false));
    assert!(plain.modified.unwrap().abs_diff(1_706_933_106) < 86_400, "{plain:?}");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
    assert!(get(" leading").modified.unwrap().abs_diff(now) < 180, "{name}: {:?} and {now}", get(" leading"));
    assert_eq!((get("a folder").kind, get(".hidden").size, get("ünï [1]*.txt").size), (Kind::Folder, 0, 1));
    let links = list(&l, &s, &format!("{dir}/links")).await;
    let kind = |n: &str| links.entries.iter().find(|e| e.name == n).map(|e| (e.kind, e.link));
    assert_eq!(["to-file", "far-file", "to-box", "far-box"].map(kind), [Some((Kind::File, true)), Some((Kind::File, true)), Some((Kind::Folder, true)), Some((Kind::Folder, true))], "{name}");
    assert_eq!(links.entries.iter().find(|e| e.name == "far-file").unwrap().size, 5, "{name}: of what it leads to");
    // ProFTPD does not mention this one.
    assert_eq!(kind("lost"), (![PRO.0, TWO.0].contains(&name)).then_some((Kind::Other, true)), "{name}");

    // Here, there again under another name, and the same bytes, dates and permissions at each step.
    let docs = l.core.paths.home.join("Documents").canonicalize().unwrap_or_else(|_| {
        std::fs::create_dir(l.core.paths.home.join("Documents")).unwrap();
        l.core.paths.home.join("Documents").canonicalize().unwrap()
    });
    l.os.yes.store(true, std::sync::atomic::Ordering::Relaxed);
    let t = copy(&l, &s, &mac, &[&format!("{dir}/src")], &shown(&docs).unwrap(), "ask").await;
    assert_eq!((t.state, t.files, t.done, t.total), (State::Done, 48, t.total, t.total), "{name}: {t:?}");
    let there = docs.join("src");
    assert_eq!(std::fs::metadata(there.join("plain.txt")).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1_706_933_106, "{name}: to the second");
    assert_eq!(std::fs::metadata(there.join("big.bin")).unwrap().len(), 3_000_000);
    let t = copy(&l, &mac, &s, &[&shown(&there).unwrap()], &format!("{dir}/links"), "ask").await;
    assert_eq!((t.state, t.files), (State::Done, 48), "{name}: {t:?}");
    let (a, b) = (run(&l, &ssh, &format!("cd {dir}/src && {SUMS}")).await, run(&l, &ssh, &format!("cd {dir}/links/src && {SUMS}")).await);
    // Windows does not have all of these names, and gives the nearest that it has.
    let a = if cfg!(windows) { a.replace(['"', '*'], "_") } else { a };
    assert!(a.lines().count() == 51 && a == b, "{name}: {a}\n{b}");
    assert_eq!(run(&l, &ssh, &format!("cd {dir}/links/src && stat -c '%a %Y' plain.txt; find . -name '.*part*' -o -name '*-old'")).await, if cfg!(windows) { "644 1706933106\n" } else { "640 1706933106\n" }, "{name}");

    // Asked first, then replaced, and what a link leads to is replaced without losing the link.
    std::fs::write(there.join("to-file"), "changed").unwrap();
    let args = json!({ "id": mac.id, "to": s.id, "paths": [shown(&there.join("to-file")).unwrap()], "dir": format!("{dir}/links"), "onConflict": "ask" });
    assert_eq!(call(&l, "files_copy", args).await.unwrap()["conflicts"], json!(["to-file"]), "{name}");
    let t = copy(&l, &mac, &s, &[&shown(&there.join("to-file")).unwrap()], &format!("{dir}/links"), "replace").await;
    assert_eq!(t.state, State::Done, "{name}: {t:?}");
    assert_eq!(run(&l, &ssh, &format!("cd {dir}/links && cat file && readlink to-file && ls -A")).await.matches("part").count(), 0);
    assert_eq!(run(&l, &ssh, &format!("cd {dir}/links && cat file && readlink to-file")).await, "changedfile\n", "{name}");

    // Within the server, folder and all.
    let t = copy(&l, &s, &s, &[&format!("{dir}/src/big.bin"), &format!("{dir}/src/a folder")], &format!("{dir}/links/box"), "ask").await;
    assert_eq!((t.state, t.files, t.done), (State::Done, 42, t.total), "{name}: {t:?}");
    assert_eq!(run(&l, &ssh, &format!("cd {dir} && cmp src/big.bin links/box/big.bin && diff -r src/'a folder' links/box/'a folder' && echo same")).await, "same\n", "{name}");

    // New folder, new name, and deleting stays on this side of a link.
    let f = open_files(&l, &s);
    f.make_folder(&dir, "new [x]").await.unwrap();
    assert_eq!(f.make_folder(&dir, "new [x]").await.unwrap_err().code, Code::Conflict);
    f.rename(&dir, "new [x]", "newer é").await.unwrap();
    assert_eq!(f.rename(&dir, "newer é", "src").await.unwrap_err().code, Code::Conflict);
    assert!(f.make_folder(&dir, "two\nlines").await.is_err());
    assert!(f.delete(&[format!("{dir}/links")]).await.unwrap() > 90, "{name}");
    assert_eq!(run(&l, &ssh, &format!("cd {dir} && ls && cat src/plain.txt && ls -A src | wc -l")).await, "newer é\nsrc\nhello8\n", "{name}");
    let e = f.list(Some(&format!("{dir}/none"))).await.unwrap_err();
    assert!(e.message.starts_with("Could not open that folder"), "{e:?}");
    f.delete(std::slice::from_ref(&dir)).await.unwrap();
    assert_eq!(run(&l, &ssh, &format!("ls -d {dir} 2>/dev/null")).await, "", "{name}");
    l.core.close_session(&s.id);
    assert_eq!(s.closed().await, (None, true));
    let e = l.core.store.read(|db| db.history.iter().find(|e| e.host_id == h.id).cloned().unwrap());
    assert!(e.ok && e.ended_at.is_some());
    assert!(!s.rec.events.lock().unwrap().iter().any(|e| matches!(e, Event::Notice { .. })));
    l.core.close_all().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn there_and_back_plainly() {
    there_and_back(PLAIN).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn there_and_back_with_tls() {
    there_and_back(TLS).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn there_and_back_with_lists_for_programs() {
    there_and_back(PRO).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn there_and_back_with_tls_from_the_start() {
    there_and_back(START).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_server_that_lets_two_in() {
    let _turn = ONE_TEST.lock().await;
    there_and_back(TWO).await;
}

/// Copies from one FTP server to another, in both directions at once, and to one with SSH.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn from_one_server_to_another() {
    let _turn = ONE_TEST.lock().await;
    let l = lab();
    let ssh = l.host(l.profile(2201, Some("id_ed25519")));
    let (a, b, c) = (files(&l, &saved(&l, TLS)), files(&l, &saved(&l, TWO)), l.purpose(&ssh, Purpose::Files, trust));
    for s in [&a, &b, &c] {
        s.connected().await;
    }
    let dir = scratch();
    run(&l, &ssh, &format!("mkdir -p {dir}/one/x {dir}/two/y {dir}/to && cd {dir} && for i in $(seq 25); do head -c 40000 /dev/urandom > one/x/$i; head -c 40000 /dev/urandom > two/y/$i; done")).await;
    let (x, y) = (format!("{dir}/one/x"), format!("{dir}/two/y"));
    let (one, two) = (format!("{dir}/one"), format!("{dir}/two"));
    let (from_x, from_y) = ([x.as_str()], [y.as_str()]);
    let (t, u, v) = tokio::join!(copy(&l, &a, &b, &from_x, &two, "ask"), copy(&l, &b, &a, &from_y, &one, "ask"), copy(&l, &b, &c, &from_y, &dir, "ask"));
    for t in [t, u, v] {
        assert_eq!((t.state, t.files, t.done), (State::Done, 25, 1_000_000), "{t:?}");
    }
    let t = copy(&l, &c, &b, &from_x, &format!("{dir}/to"), "ask").await;
    assert_eq!(t.state, State::Done, "{t:?}");
    assert_eq!(run(&l, &ssh, &format!("cd {dir} && diff -r one two && diff -r two/y y && diff -r one/x to/x && ls one && rm -r {dir}")).await, "x\ny\n");
    l.core.close_all().await;
}

/// The certificate is looked at before anything is said, and once is enough.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn certificates_are_asked_about() {
    let l = lab();
    let h = saved(&l, TLS);
    let answer = |a: fn() -> Answer| move |q: &Question| match q {
        Question::Certificate { .. } => a(),
        q => panic!("asked {q:?}"),
    };
    let s = l.purpose(&h, Purpose::Files, answer(|| Answer::Cancel));
    assert_eq!(s.failed().await.code, Code::Cancelled);
    let Question::Certificate { host, port, fingerprint, known, why } = s.questions().remove(0) else { panic!() };
    assert_eq!((host.as_str(), port, known), ("127.0.0.1", TLS.0, None));
    assert!(fingerprint.len() == 95 && fingerprint.matches(':').count() == 31, "{fingerprint}");
    assert!(why.starts_with("Nobody") || why.starts_with("It was made for another name"), "{why}");
    let ssh = l.host(l.profile(2201, Some("id_ed25519")));
    let real = run(&l, &ssh, "openssl x509 -in /etc/ssh/tls.crt -noout -fingerprint -sha256").await;
    assert_eq!(real.trim().split('=').nth(1), Some(fingerprint.as_str()), "as OpenSSL shows it");

    // Only for this time.
    let s = l.purpose(&h, Purpose::Files, answer(|| Answer::TrustOnce));
    let info = s.connected().await;
    assert_eq!((info.host_key_fingerprint.as_str(), info.cipher.as_str()), (fingerprint.as_str(), "TLS 1.2"));
    // The other connections of the same visit do not ask again.
    open_files(&l, &s).edit("/etc/hostname", &l.core.paths.data_dir.join("edit")).await.unwrap();
    assert!(l.core.store.read(|db| db.certificates.is_empty()));

    // For good.
    l.purpose(&h, Purpose::Files, answer(|| Answer::Trust)).connected().await;
    l.purpose(&h, Purpose::Files, silent).connected().await;
    let kept = l.core.store.read(|db| db.certificates.clone());
    assert_eq!(kept, [Certificate { hostname: "127.0.0.1".into(), port: TLS.0, fingerprint: fingerprint.clone() }]);

    // Another one than last time.
    l.core.store.write(|db| {
        db.certificates[0].fingerprint = "00:11".into();
        Ok(())
    })
    .unwrap();
    let s = l.purpose(&h, Purpose::Files, answer(|| Answer::Cancel));
    assert_eq!(s.failed().await.code, Code::Cancelled);
    assert!(matches!(&s.questions()[0], Question::Certificate { known: Some(k), .. } if k == "00:11"));
    l.purpose(&h, Purpose::Files, answer(|| Answer::Trust)).connected().await;
    assert_eq!(l.core.store.read(|db| db.certificates.clone()), kept);
    call(&l, "forget_certificate", json!({ "hostname": "127.0.0.1", "port": TLS.0 })).await.unwrap();
    assert!(l.core.store.read(|db| db.certificates.is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn passwords_are_asked_for_kept_and_tested() {
    let l = lab();
    let account = |h: &Host| password_account(&h.id, &h.profiles[0].id);
    let words = |answers: &[&str], remember: bool| {
        let mut left: Vec<String> = answers.iter().rev().map(|s| s.to_string()).collect();
        move |q: &Question| match q {
            Question::Certificate { .. } => Answer::Trust,
            Question::Password { .. } => Answer::Secret { value: secret(&left.pop().expect("one question too many")), remember },
            q => panic!("asked {q:?}"),
        }
    };
    let reasons = |s: &Live| s.questions().into_iter().filter_map(|q| if let Question::Password { reason, .. } = q { Some(reason.unwrap_or_default()) } else { None }).collect::<Vec<_>>();

    // Wrong, then right and to be kept. A plain connection is not silent about being one.
    let h = l.host(ftp(&l, PLAIN));
    let s = l.purpose(&h, Purpose::Files, words(&["nope", PASS], true));
    s.connected().await;
    let why = reasons(&s);
    assert!(why[0].contains("without encryption") && why[1].contains("not accepted"), "{why:?}");
    assert_eq!(l.core.secrets.get(&account(&h)).unwrap().unwrap().as_str(), PASS);
    let now = || l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).cloned().unwrap());
    assert!(now().profiles[0].has_saved_password);
    l.purpose(&now(), Purpose::Files, silent).connected().await;

    // A saved one that is not right any more, and giving up.
    l.core.secrets.set(&account(&h), "old").unwrap();
    let s = l.purpose(&now(), Purpose::Files, words(&["a", "b", "c"], true));
    let e = s.failed().await;
    assert_eq!((e.code, reasons(&s).len()), (Code::AuthFailed, 3), "{e:?}");
    assert!(reasons(&s)[0].contains("saved password was not accepted"));
    assert_eq!(l.core.secrets.get(&account(&h)).unwrap().unwrap().as_str(), "old", "only a right one is kept");
    let failed = l.core.store.read(|db| db.history.iter().any(|e| e.host_id == h.id && !e.ok));
    assert!(failed, "it counts as a visit that did not work");

    // Trying it out from the sheet.
    let rec = |script: Script| Arc::new(Recorder { events: Default::default(), text: Default::default(), script: std::sync::Mutex::new(script), prompts: l.core.prompts.clone(), ack: Default::default() });
    let test = |at, password: Option<&str>, username: &str| TestRequest { session_id: new_id(), profile: Profile { username: username.into(), ..ftp(&l, at) }, host_id: None, password: password.map(secret) };
    let info = l.core.test_connection(test(TLS, Some(PASS), "tester"), rec(Box::new(vouch))).await.unwrap();
    assert_eq!((info.signed_in_with.as_str(), info.cipher.as_str(), info.hops), ("password", "TLS 1.2", 1));
    let rec2 = rec(Box::new(words(&[PASS], true)));
    l.core.test_connection(test(PLAIN, None, "tester"), rec2.clone()).await.unwrap();
    assert!(rec2.events.lock().unwrap().iter().any(|e| matches!(e, Event::Prompt { question: Question::Password { can_save: false, .. }, .. })), "there is no host yet to save it for");
    // This one lets anybody in, and nobody is asked for a name or an address.
    let info = l.core.test_connection(test(PLAIN, None, ""), rec(Box::new(silent))).await.unwrap();
    assert_eq!(info.signed_in_with, "no password");
    // This one does not.
    let e = l.core.test_connection(test(PRO, None, ""), rec(Box::new(words(&["x", "y", "z"], false)))).await.unwrap_err();
    assert_eq!(e.code, Code::AuthFailed, "{e:?}");

    // What the server wants is said before the password goes out.
    for at in [(TLS.0, Encryption::Off), (PRO.0, Encryption::Off)] {
        let e = l.core.test_connection(test(at, Some(PASS), "tester"), rec(Box::new(silent))).await.unwrap_err();
        assert!(e.message.contains("only accepts encrypted"), "{e:?}");
    }
    let e = l.core.test_connection(test((PLAIN.0, Encryption::Tls), Some(PASS), "tester"), rec(Box::new(silent))).await.unwrap_err();
    assert!(e.message.contains("does not offer encryption"), "{e:?}");
    // The wrong kind of encryption, another kind of server, and none.
    for (at, code) in [((START.0, Encryption::Tls), Code::NotSsh), ((TLS.0, Encryption::FromTheStart), Code::NotSsh), ((2201, Encryption::Off), Code::NotSsh), ((2399, Encryption::Off), Code::Refused)] {
        let p = Profile { advanced: Advanced { connect_timeout_secs: 5, ..Default::default() }, ..ftp(&l, at) };
        let e = l.core.test_connection(TestRequest { session_id: new_id(), profile: p, host_id: None, password: Some(secret(PASS)) }, rec(Box::new(silent))).await.unwrap_err();
        assert_eq!(e.code, code, "{at:?}: {e:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn through_a_jump_host_and_only_files() {
    let l = lab();
    let bastion = l.host(l.profile(2201, Some("id_ed25519")));
    let mut p = ftp(&l, TLS);
    p.advanced.forward_agent = true;
    p.advanced.startup_command = "ls".into();
    p.jumps = vec![Jump::Host { host_id: bastion.id.clone(), profile_id: None }];
    let h = l.host(p);
    assert!(!h.profiles[0].advanced.forward_agent && h.profiles[0].advanced.startup_command.is_empty() && h.profiles[0].encryption == Encryption::Tls);
    let s = l.purpose(&h, Purpose::Files, |q| match q {
        Question::Password { .. } => Answer::Secret { value: secret(PASS), remember: false },
        q => vouch(q),
    });
    let info = s.connected().await;
    assert_eq!((info.hops, info.address), (2, None));
    let dir = scratch();
    run(&l, &bastion, &format!("mkdir {dir} && head -c 2000000 /dev/urandom > {dir}/a")).await;
    // Files of their own connections go the same way.
    let t = copy(&l, &s, &s, &[&format!("{dir}/a")], &dir, "keepBoth").await;
    assert_eq!(t.state, State::Done, "{t:?}");
    assert_eq!(run(&l, &bastion, &format!("cd {dir} && cmp a 'a (2)' && echo same; rm -r {dir}")).await, "same\n");

    // Everything else needs SSH, and says so.
    let refused = |purpose| {
        let rec = Arc::new(Recorder { events: Default::default(), text: Default::default(), script: std::sync::Mutex::new(Box::new(silent)), prompts: l.core.prompts.clone(), ack: Default::default() });
        l.core.open_session(OpenRequest { session_id: new_id(), host_id: h.id.clone(), purpose, cols: 80, rows: 24, ..Default::default() }, rec).unwrap_err().message
    };
    assert!(refused(Purpose::Shell).contains("no terminal"));
    for purpose in [Purpose::Stats { every: None }, Purpose::Run { command: "ls".into() }, Purpose::FilesAs { user: "root".into(), via: Via::Su }] {
        assert!(refused(purpose).contains("FTP"));
    }
    // What is only for FTP does not stay on anything else.
    let kept = l.host(Profile { encryption: Encryption::Off, ..l.profile(2201, Some("id_ed25519")) });
    assert_eq!(kept.profiles[0].encryption, Encryption::Tls);
}

/// Stopping in the middle, a file that is edited, and a server that hangs up in between.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn stopping_editing_and_hanging_up() {
    let _turn = ONE_TEST.lock().await;
    let l = lab();
    let ssh = l.host(l.profile(2201, Some("id_ed25519")));
    let (s, mac) = (files(&l, &saved(&l, TWO)), here(&l));
    s.connected().await;
    mac.connected().await;
    let dir = scratch();
    run(&l, &ssh, &format!("mkdir {dir} && echo one > {dir}/note.txt")).await;
    let big = l.core.paths.home.join("big");
    std::fs::File::create(&big).unwrap().set_len(3_000_000_000).unwrap();
    let r = call(&l, "files_copy", json!({ "id": mac.id, "to": s.id, "paths": [shown(&big).unwrap()], "dir": dir, "onConflict": "ask" })).await.unwrap();
    let id = r["transfer"].as_str().unwrap().to_string();
    s.until("it to be under way", |e, _| e.iter().any(|e| matches!(e, Event::Transfer { transfer } if transfer.done > 0)).then_some(())).await;
    // Looking around goes on meanwhile.
    assert_eq!(list(&l, &s, &dir).await.entries.iter().filter(|e| e.name == "note.txt").count(), 1);
    open_files(&l, &s).cancel(&id);
    assert_eq!(ended(&s, &id).await.state, State::Cancelled);
    assert_eq!(run(&l, &ssh, &format!("ls -A {dir}")).await, "note.txt\n", "nothing half done stays");

    // Saved in the editor means saved on the server.
    let path = format!("{dir}/note.txt");
    let edit = open_files(&l, &s).edit(&path, &l.core.paths.data_dir.join("edit")).await.unwrap();
    let save = |all: &[Event], n: usize| {
        let done = |e: &Event| if let Event::Transfer { transfer: t } = e { (t.name == "note.txt" && !matches!(t.state, State::Running | State::Counting)).then(|| t.clone()) } else { None };
        all.iter().filter_map(done).nth(n)
    };
    for (n, text) in ["two\n", "three\n"].iter().enumerate() {
        std::fs::write(&edit, text).unwrap();
        let t = s.until("the save", |e, _| save(e, n)).await;
        assert_eq!((t.state, t.note.as_deref()), (State::Done, Some("Saved to the server.")));
        assert_eq!(run(&l, &ssh, &format!("cat {path}")).await, *text);
    }
    // Someone else was there first.
    run(&l, &ssh, &format!("echo from someone else > {path}")).await;
    std::fs::write(&edit, "four\n").unwrap();
    let t = s.until("the refusal", |e, _| save(e, 2)).await;
    assert!(t.state == State::Failed && t.note.as_ref().unwrap().contains("changed on the server"), "{t:?}");
    assert_eq!(run(&l, &ssh, &format!("cat {path}")).await, "from someone else\n");

    // The server ends every connection, and the next click just works. Only this one, because other
    // tests are busy with the others.
    assert_eq!(run(&l, &ssh, "pkill -u tester -P $(cat /run/proftpd-2307.pid) && echo gone; sleep 0.3").await, "gone\n");
    assert_eq!(list(&l, &s, &dir).await.entries.len(), 1);
    let t = copy(&l, &s, &mac, &[&path], &shown(&l.core.paths.home).unwrap(), "ask").await;
    assert_eq!(t.state, State::Done, "{t:?}");
    run(&l, &ssh, &format!("rm -r {dir}")).await;
    l.core.close_all().await;
}
