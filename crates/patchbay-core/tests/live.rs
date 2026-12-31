//! Real connections to the throwaway server in `e2e/sshd`. Start it with `e2e/sshd/up.sh`, then:
//! `cargo test -p patchbay-core --test live -- --ignored`

mod common;

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use patchbay_core::Code;
#[cfg(unix)]
use patchbay_core::agent::Agent;
use patchbay_core::core::TestRequest;
use patchbay_core::model::*;
use patchbay_core::secrets::{password_account, secret_for_tests as secret};
use patchbay_core::session::Event;
use patchbay_core::session::prompt::{Answer, Question};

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
async fn certificates_vouch_for_servers() {
    let l = lab();
    let host = |port| l.host(l.profile(port, Some("id_ed25519")));
    let ca = std::fs::read_to_string(keys_dir().join("../keys/ca.pub")).unwrap();
    // Nobody is trusted yet, so the server is asked about like any other.
    let s = l.open(&host(2207), trust);
    assert!(s.connected().await.vouched_by.is_none());
    assert_eq!(s.questions().len(), 1);
    std::fs::remove_file(&l.core.known.user_file).unwrap();
    l.core.known.add_authority("127.0.0.*", &ca).unwrap();
    let before = l.known_hosts();
    let never = |q: &Question| -> Answer { panic!("asked {q:?}") };
    let s = l.open(&host(2207), never);
    let info = s.connected().await;
    assert_eq!((info.vouched_by, info.host_key_algorithm.as_str()), (Some(l.core.known.authorities()[0].fingerprint.clone()), "ssh-ed25519"));
    assert_eq!(l.known_hosts(), before, "nothing needs remembering");
    for (port, why) in [(2208, "another server"), (2209, "expired")] {
        let e = l.open(&host(port), never).failed().await;
        assert!(e.code == Code::HostKeyRejected && e.message.contains(why), "{e:?}");
    }
    // Servers without a certificate are asked about as before.
    let s = l.open(&host(2201), trust);
    s.connected().await;
    assert_eq!(s.questions().len(), 1);
    // An authority that was withdrawn vouches for nobody.
    let ca_line = ca.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    std::fs::write(&l.core.known.user_file, format!("{before}@revoked * {ca_line}\n")).unwrap();
    assert_eq!(l.open(&host(2207), never).failed().await.code, Code::HostKeyRevoked);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_certificate_beside_the_key_signs_in() {
    let l = lab();
    let put = |name: &str| std::fs::copy(keys_dir().join(format!("../certs/{name}-cert.pub")), l.core.paths.ssh_dir.join(format!("{name}-cert.pub"))).unwrap();
    // The server knows none of these keys, only the authority.
    let h = l.host(l.profile(2207, Some("stranger")));
    assert_eq!(l.open(&h, |q| if matches!(q, Question::HostKey { .. }) { Answer::Trust } else { Answer::Cancel }).failed().await.code, Code::Cancelled);
    put("stranger");
    assert_eq!(l.open(&h, trust).connected().await.signed_in_with, "key stranger and its certificate");
    // It is for someone else, but the server knows the key itself.
    put("lab_ecdsa");
    assert_eq!(l.open(&l.host(l.profile(2207, Some("lab_ecdsa"))), trust).connected().await.signed_in_with, "key lab_ecdsa");
    // Out of date, and so not even offered.
    put("old_pem");
    assert_eq!(l.open(&l.host(l.profile(2207, Some("old_pem"))), trust).connected().await.signed_in_with, "key old_pem");
    let keys = l.core.snapshot().await.unwrap().keys;
    let cert = |n: &str| keys.iter().find(|k| k.name == n).unwrap().certificate.clone();
    let c = cert("stranger").unwrap();
    assert_eq!((c.users, c.until, c.expired), (vec!["tester".to_string()], None, false));
    assert!(cert("old_pem").unwrap().expired && cert("team_rsa").is_none());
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
#[cfg(unix)] // Windows' agent is a system service, so there is no way to start one just for a test.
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

/// What iTerm or Terminal would run, run here by the same `/bin/sh`. On Windows, what Command Prompt would.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn another_terminal_app_reaches_the_same_place() {
    let l = lab();
    let gate = l.host(l.profile(2201, Some("id_ed25519")));
    let mut p = l.profile(2299, Some("lab_ecdsa"));
    p.jumps = vec![Jump::Host { host_id: gate.id.clone(), profile_id: None }];
    // Windows' ssh keeps the doubled `%` that newer versions turn back into one, so it is refused there.
    let percent = if cfg!(windows) { "" } else { "%" };
    let odd_value = format!("100{percent} \"$(id)\" \\ ok");
    p.advanced.env = vec![EnvVar { name: "PATCHBAY_TEST".into(), value: odd_value.clone() }, EnvVar { name: "PATCHBAY_TWO".into(), value: "second".into() }];
    p.advanced.startup_command = "echo \"[$PATCHBAY_TEST|$PATCHBAY_TWO|$SSH_CONNECTION]\"\nexit 5".into();
    let h = l.host(p);
    // Trust both servers first. The other terminal shares the same known_hosts.
    l.open(&h, trust).connected().await;
    assert_eq!(l.core.open_external("t", &h.id, None, None).await.unwrap(), "Test");
    let launch = OPENED.lock().unwrap().clone().unwrap();
    let text = std::fs::read_to_string(&launch).unwrap() + &std::fs::read_to_string(launch.with_extension("conf")).unwrap();
    assert!(!text.contains("PRIVATE"));
    #[cfg(unix)]
    let run = {
        let mut c = Command::new("/bin/sh");
        c.arg(&launch);
        c
    };
    #[cfg(windows)]
    let run = {
        use patchbay_core::external::windows::{Shell, command, ssh};
        use std::os::windows::process::CommandExt;
        let mut c = command(Shell::CommandPrompt, &Shell::CommandPrompt.program().unwrap(), &ssh().unwrap(), &launch);
        c.creation_flags(0); // In this window, so the output can be read.
        c
    };
    let mut run = tokio::process::Command::from(run);
    let out = tokio::time::timeout(Duration::from_secs(20), run.env("TERM", "xterm").stdin(std::process::Stdio::null()).output())
        .await
        .unwrap()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains(&format!("[{odd_value}|second|")), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(said.contains(" 2299]"), "{said}");
    assert_eq!(out.status.code(), Some(5));
    let mut odd = l.profile(2201, Some("id_ed25519"));
    odd.advanced.env = vec![EnvVar { name: "PATCHBAY_X".into(), value: "${HOME}".into() }];
    assert!(l.core.open_external("t", &l.host(odd).id, None, None).await.is_err(), "ssh would expand this one");
    if cfg!(windows) {
        let mut odd = l.profile(2201, Some("id_ed25519"));
        odd.advanced.env = vec![EnvVar { name: "PATCHBAY_X".into(), value: "100%".into() }];
        assert!(l.core.open_external("t", &l.host(odd).id, None, None).await.is_err());
    }
    assert!(l.core.open_external("not-installed", &h.id, None, None).await.is_err());
}
