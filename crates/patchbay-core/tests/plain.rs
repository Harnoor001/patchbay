//! Hosts that do not speak SSH, against the servers in `e2e/sshd`.
//! `cargo test -p patchbay-core --test plain -- --ignored`

mod common;

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::path::PathBuf;
use std::time::Duration;

use common::*;
use patchbay_core::Code;
use patchbay_core::core::{Purpose, TestRequest};
use patchbay_core::model::*;
use patchbay_core::secrets::secret_for_tests as secret;
#[cfg(unix)]
use patchbay_core::session::Event;
use patchbay_core::session::prompt::{Answer, Question};

fn silent(q: &Question) -> Answer {
    panic!("asked {q:?}")
}

fn telnet(l: &Lab) -> Profile {
    Profile { protocol: Protocol::Telnet, username: String::new(), ..l.profile(2301, None) }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn telnet_signs_in_and_keeps_its_size() {
    let l = lab();
    let h = l.host(telnet(&l));
    let s = l.open(&h, silent);
    s.connected().await;
    s.sees("login: ").await;
    s.type_in("tester\r").await;
    s.sees("Password:").await;
    // A saved password goes in with one click here too, and is not shown.
    l.core.enter_password(&s.id, Some(secret(PASS))).await.unwrap();
    s.sees("$ ").await;
    l.core.keep_password(&s.id, true).unwrap();
    assert!(l.core.store.read(|db| db.hosts[0].profiles[0].has_saved_password));
    s.type_in("echo $TERM-$((6*7)); stty size\r").await;
    s.sees("xterm-256color-42").await;
    s.sees("30 100").await;
    l.core.resize(&s.id, 77, 22);
    tokio::time::sleep(Duration::from_millis(200)).await;
    s.type_in("stty size; printf 'caf\\303\\251 \\377!\\n' | od -An -tx1; echo é-$((5*5))\r").await;
    s.sees("22 77").await;
    s.sees("é-25").await;
    // Ctrl-C reaches the program, and a flood of text does not get lost.
    s.type_in("sleep 60\r").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    s.type_in("\u{3}seq 1 60000 | tail -c 300000 | md5sum; seq 1 60000; echo end-$((7*7))\r").await;
    s.sees("end-49").await;
    let text = String::from_utf8_lossy(&s.rec.text.lock().unwrap()).into_owned();
    assert!(!text.contains(PASS) && (1..=60000).step_by(997).all(|n| text.contains(&format!("\n{n}\r"))));
    s.type_in("exit\r").await;
    assert_eq!(s.closed().await, (None, false));
    let e = l.core.store.read(|db| db.history[0].clone());
    assert!(e.ok && e.key_id.is_none() && e.ended_at.is_some());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn telnet_goes_through_a_jump_host() {
    let l = lab();
    let bastion = l.host(l.profile(2201, Some("id_ed25519")));
    let mut p = telnet(&l);
    p.username = "tester".into();
    p.jumps = vec![Jump::Host { host_id: bastion.id.clone(), profile_id: None }];
    let h = l.host(p.clone());
    let s = l.open(&h, trust);
    assert_eq!(s.connected().await.hops, 2);
    // This server asks for the name even when it has been told.
    s.sees("login: ").await;
    s.type_in("tester\r").await;
    s.sees("Password:").await;
    l.core.enter_password(&s.id, Some(secret(PASS))).await.unwrap();
    s.type_in("whoami\r").await;
    s.sees("tester\r\n").await;
    l.core.close_session(&s.id);
    assert_eq!(s.closed().await, (None, true));
    // Nothing listens there.
    p.port = 2398;
    let e = l.open(&l.host(p), silent).failed().await;
    assert_eq!(e.code, Code::JumpFailed);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn what_needs_ssh_says_so() {
    let l = lab();
    let mut p = telnet(&l);
    p.advanced.forward_agent = true;
    p.advanced.startup_command = "ls".into();
    p.auth = AuthMethod::Key;
    p.key_id = l.key("team_rsa");
    let h = l.host(p.clone());
    let kept = &h.profiles[0];
    assert!(kept.key_id.is_none() && kept.auth == AuthMethod::Password && !kept.advanced.forward_agent && kept.advanced.startup_command.is_empty());
    for purpose in [Purpose::Files, Purpose::Stats { every: None }, Purpose::Run { command: "ls".into() }] {
        let rec = std::sync::Arc::new(Recorder { events: Default::default(), text: Default::default(), script: std::sync::Mutex::new(Box::new(silent)), prompts: l.core.prompts.clone(), ack: Default::default() });
        let req = patchbay_core::core::OpenRequest { session_id: new_id(), host_id: h.id.clone(), purpose, cols: 80, rows: 24, ..Default::default() };
        let e = l.core.open_session(req, rec).unwrap_err();
        assert!(e.message.contains("Telnet"), "{e:?}");
    }
    assert!(l.core.open_external("t", &h.id, None, None).await.unwrap_err().message.contains("Telnet"));
    // It cannot be a jump host either.
    let mut through = l.profile(2201, Some("id_ed25519"));
    through.jumps = vec![Jump::Host { host_id: h.id.clone(), profile_id: None }];
    let bad: Host = serde_json::from_value(serde_json::json!({ "name": "x", "profiles": [through] })).unwrap();
    assert!(l.core.save_host(bad, Default::default()).unwrap_err().message.contains("jump host"));
    // Testing reaches it, or says why not.
    let test = |port| TestRequest { session_id: new_id(), profile: Profile { port, ..p.clone() }, host_id: None, password: None };
    let rec = |l: &Lab| std::sync::Arc::new(Recorder { events: Default::default(), text: Default::default(), script: std::sync::Mutex::new(Box::new(silent)), prompts: l.core.prompts.clone(), ack: Default::default() });
    l.core.test_connection(test(2301), rec(&l)).await.unwrap();
    assert_eq!(l.core.test_connection(test(2399), rec(&l)).await.unwrap_err().code, Code::Refused);
}

/// The two ends of a virtual cable. This end plays the equipment.
#[cfg(unix)]
fn cable() -> (std::fs::File, PathBuf, Box<dyn std::any::Any>) {
    let pair = portable_pty::native_pty_system().openpty(portable_pty::PtySize::default()).unwrap();
    let path = pair.master.tty_name().unwrap();
    // The same end once more, so that it can be read and written plainly.
    // SAFETY: the number belongs to `pair`, which is still open.
    let end = unsafe { std::os::fd::BorrowedFd::borrow_raw(pair.master.as_raw_fd().unwrap()) };
    let device = std::fs::File::from(end.try_clone_to_owned().unwrap());
    (device, path, Box::new(pair))
}

#[cfg(unix)] // Windows has no virtual ports without a driver.
#[tokio::test(flavor = "multi_thread")]
async fn a_serial_port_is_a_terminal() {
    let l = lab();
    let (mut device, path, pair) = cable();
    let port = |path: &str| Profile { protocol: Protocol::Serial, hostname: path.into(), ..l.profile(22, None) };
    let h = l.host(port(path.to_str().unwrap()));
    assert_eq!((h.profiles[0].port, h.profiles[0].line.speed), (0, 115_200));
    let s = l.open(&h, silent);
    s.connected().await;
    device.write_all(b"switch>\xff ").unwrap();
    s.sees("switch>").await;
    s.type_in("enable\r").await;
    let mut got = [0; 7];
    device.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"enable\r", "nothing is changed on the way");
    device.write_all(b"\r\nPassword: ").unwrap();
    s.sees("Password: ").await;
    l.core.enter_password(&s.id, Some(secret("cisco 1"))).await.unwrap();
    let mut got = [0; 8];
    device.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"cisco 1\r");
    l.core.send_break(&s.id).await.unwrap();
    // One program at a time.
    let e = l.open(&h, silent).failed().await;
    assert!(e.message.contains("Another program"), "{e:?}");
    // Pulling out the cable is noticed.
    drop(device);
    drop(pair);
    let e = s.failed().await;
    assert!(e.code == Code::ConnectionLost && e.message.contains("unplugged"), "{e:?}");
    // Not the same name again: the system may have given it to another program by now.
    let e = l.open(&l.host(port("/dev/cu.patchbay-is-not-there")), silent).failed().await;
    assert_eq!(e.code, Code::Unreachable, "{e:?}");
    // No other file can be opened this way.
    for bad in ["/etc/passwd", "/dev/disk0", "/dev/cu./../disk0", "/dev/random", ""] {
        let h: Host = serde_json::from_value(serde_json::json!({ "name": "x", "profiles": [port(bad)] })).unwrap();
        assert_eq!(l.core.save_host(h, Default::default()).unwrap_err().code, Code::Invalid, "{bad}");
    }
    assert!(!s.rec.events.lock().unwrap().iter().any(|e| matches!(e, Event::Notice { .. })));
}

/// A backup can come from the other system, so the names of both are kept.
#[test]
fn serial_ports_have_the_names_of_either_system() {
    let l = lab();
    let save = |path: &str| {
        let p = Profile { protocol: Protocol::Serial, hostname: path.into(), ..l.profile(22, None) };
        let h: Host = serde_json::from_value(serde_json::json!({ "name": path, "profiles": [p] })).unwrap();
        l.core.save_host(h, Default::default()).map(|h| h.profiles[0].hostname.clone())
    };
    assert_eq!(save(" com3 ").unwrap(), "COM3");
    assert_eq!(save("COM256").unwrap(), "COM256");
    assert_eq!(save("cu.usbserial-110").unwrap(), "/dev/cu.usbserial-110");
    for bad in ["COM", "COM0", "COM03", "COM+3", "COM257", "COM3:", "COM3\\x", "\\\\.\\COM3", "C:\\Windows\\win.ini", "NUL", "LPT1"] {
        assert_eq!(save(bad).unwrap_err().code, Code::Invalid, "{bad}");
    }
}

/// What a missing port looks like is up to each system.
#[tokio::test(flavor = "multi_thread")]
async fn a_serial_port_that_is_not_there_says_so() {
    let l = lab();
    let path = if cfg!(windows) { "COM250" } else { "/dev/cu.nothing-here" };
    let h = l.host(Profile { protocol: Protocol::Serial, hostname: path.into(), ..l.profile(22, None) });
    let e = l.open(&h, silent).failed().await;
    assert!(e.code == Code::Unreachable && e.message.contains("not plugged in"), "{e:?}");
}
