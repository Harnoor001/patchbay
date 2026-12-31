//! Files, ports, keys, tmux, containers and the rest, against the server in `e2e/sshd`.
//! `cargo test -p patchbay-core --test features -- --ignored`

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use patchbay_core::agent::Agent;
use patchbay_core::core::{OpenRequest, Purpose};
use patchbay_core::model::*;
use patchbay_core::secrets::{database_account, password_account, sudo_account, secret_for_tests as secret};
use patchbay_core::session::Event;
use patchbay_core::session::files::{Kind, OnConflict, State, Transfer};
use patchbay_core::session::prompt::{Answer, Question};
use patchbay_core::session::x11::Display;
use patchbay_core::{Code, rpc};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn silent(q: &Question) -> Answer {
    panic!("asked {q:?}")
}

/// A folder of its own on the server, so tests can run side by side.
fn scratch() -> String {
    format!("/tmp/t-{}", new_id())
}

async fn transfer(s: &Live, id: &str) -> Transfer {
    s.until("the copy to end", |e, _| {
        e.iter().rev().find_map(|e| match e {
            Event::Transfer { transfer } if transfer.id == id && !matches!(transfer.state, State::Counting | State::Running) => Some(transfer.clone()),
            _ => None,
        })
    })
    .await
}

async fn run(l: &Lab, h: &Host, command: &str) -> (Option<u32>, String) {
    let s = l.purpose(h, Purpose::Run { command: command.into() }, trust);
    let (status, _) = s.closed().await;
    let text = String::from_utf8_lossy(&s.rec.text.lock().unwrap()).into_owned();
    (status, text)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn files_go_up_and_down_unchanged() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.purpose(&h, Purpose::Files, trust);
    s.connected().await;
    let files = l.core.session_files(&s.id).unwrap();
    assert_eq!(files.list(None).await.unwrap().path, "/home/tester");

    let dir = scratch();
    let (parent, name) = dir.rsplit_once('/').unwrap();
    files.make_folder(parent, name).await.unwrap();
    assert_eq!(files.make_folder(parent, name).await.unwrap_err().code, Code::Conflict);

    // A folder with a large file, an empty one, odd names, a script, a link out and a link to a folder.
    let here = l.core.paths.home.join("to send");
    std::fs::create_dir_all(here.join("sub/deeper")).unwrap();
    let big: Vec<u8> = (0..9_000_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(here.join("big.bin"), &big).unwrap();
    std::fs::write(here.join("sub/empty"), "").unwrap();
    std::fs::write(here.join("sub/deeper/it's; $(id) é 🔑.txt"), "odd").unwrap();
    std::fs::write(here.join("run.sh"), "#!/bin/sh\n").unwrap();
    // Windows has no such mode, and making a link there takes special rights.
    #[cfg(unix)]
    std::fs::set_permissions(here.join("run.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(here.join(".DS_Store"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", here.join("sub/way out")).unwrap();
    let up = files.upload(std::slice::from_ref(&here), dir.clone(), OnConflict::Ask).unwrap();
    let t = transfer(&s, &up).await;
    assert_eq!((t.state, t.files, t.done, t.total), (State::Done, 4, t.total, 9_000_001 + 3 + 10), "{t:?}");
    assert!(cfg!(windows) || t.note.unwrap().contains("1 link"));
    let sum = run(&l, &h, &format!("cd '{dir}/to send' && sha256sum < big.bin && find . | sort && stat -c %a run.sh")).await.1;
    let ours: String = Sha256::digest(&big).iter().map(|b| format!("{b:02x}")).collect();
    assert!(sum.starts_with(&ours), "{sum}");
    assert!(sum.contains("./sub/deeper/it's; $(id) é 🔑.txt") && !sum.contains("DS_Store") && !sum.contains("way out") && !sum.contains("patchbay-part") && (cfg!(windows) || sum.ends_with("755\n")), "{sum}");

    // Down again, twice, and the second copy gets another name.
    run(&l, &h, &format!("cd '{dir}/to send' && ln -s /etc loop && ln -s big.bin link.bin && mkfifo pipe")).await;
    let downloads = l.core.paths.home.join("Downloads");
    for name in ["to send", "to send (2)"] {
        let id = files.download(vec![format!("{dir}/to send")], &downloads).unwrap();
        let t = transfer(&s, &id).await;
        assert_eq!((t.state, t.files), (State::Done, 5), "{t:?}");
        assert!(t.note.unwrap().contains("2 links"), "the link to a folder and the pipe");
        let got = downloads.join(name);
        assert_eq!(files.place(&id).unwrap(), got);
        assert!(std::fs::read(got.join("big.bin")).unwrap() == big && std::fs::read(got.join("link.bin")).unwrap() == big);
        assert!(got.join("sub/deeper/it's; $(id) é 🔑.txt").is_file() && !got.join("loop").exists());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::MetadataExt::mode(&got.join("run.sh").metadata().unwrap()) & 0o777, 0o755);
    }
    assert!(!std::fs::read_dir(&downloads).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("part")));

    // Names, sizes, links and modes as shown.
    let list = files.list(Some(&format!("{dir}/to send/../to send"))).await.unwrap();
    assert_eq!(list.path, format!("{dir}/to send"));
    let entry = |n: &str| list.entries.iter().find(|e| e.name == n).unwrap();
    assert_eq!((entry("big.bin").size, entry("big.bin").kind), (9_000_001, Kind::File));
    assert!(cfg!(windows) || entry("run.sh").mode == "rwxr-xr-x");
    assert_eq!((entry("loop").kind, entry("loop").link, entry("pipe").kind), (Kind::Folder, true, Kind::Other));

    // Deleting removes the link, not what it leads to.
    files.rename(&dir, "to send", "sent").await.unwrap();
    assert_eq!(files.delete(&[format!("{dir}/sent")]).await.unwrap(), 10);
    assert!(run(&l, &h, "ls /etc/passwd").await.0 == Some(0));
    assert!(files.list(Some(&dir)).await.unwrap().entries.is_empty());
    for bad in ["relative", "/", "/a/..", ""] {
        assert!(files.delete(&[bad.into()]).await.is_err(), "{bad}");
    }
    assert!(files.list(Some("/root")).await.unwrap_err().message.contains("permission"));
    assert!(files.make_folder(&dir, "a/b").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn uploads_replace_only_when_told() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.purpose(&h, Purpose::Files, trust);
    s.connected().await;
    let files = l.core.session_files(&s.id).unwrap();
    let dir = scratch();
    run(&l, &h, &format!("mkdir -p {dir}/folder.txt && cd {dir} && echo theirs > a.txt && chmod 640 a.txt && echo real > real.cfg && ln -s real.cfg link.cfg")).await;
    let mine = l.core.paths.home.join("a.txt");
    std::fs::write(&mine, "mine\n").unwrap();
    let read = async |f: &str| run(&l, &h, &format!("cat {dir}/{f}")).await.1;

    // Through the same request the window makes.
    let token = l.core.choose_files(vec![mine.clone()]).0;
    let ask = json!({ "id": s.id, "dir": dir, "token": token });
    let r = rpc::call(&l.core, "files_upload", ask.clone()).await.unwrap();
    assert_eq!(r["conflicts"], json!(["a.txt"]));
    assert_eq!(read("a.txt").await, "theirs\n");
    let with = |how: &str| {
        let mut a = ask.clone();
        a["onConflict"] = how.into();
        a
    };
    let r = rpc::call(&l.core, "files_upload", with("keepBoth")).await.unwrap();
    assert_eq!(transfer(&s, r["transfer"].as_str().unwrap()).await.state, State::Done);
    assert_eq!((read("a.txt").await, read("'a (2).txt'").await), ("theirs\n".into(), "mine\n".into()));
    assert!(rpc::call(&l.core, "files_upload", with("replace")).await.is_err(), "a token is used up");

    let up = async |name: &str| {
        let p = l.core.paths.home.join(name);
        std::fs::write(&p, "mine\n").unwrap();
        transfer(&s, &files.upload(&[p], dir.clone(), OnConflict::Replace).unwrap()).await
    };
    assert_eq!(up("a.txt").await.state, State::Done);
    assert_eq!(run(&l, &h, &format!("cat {dir}/a.txt; stat -c %a {dir}/a.txt")).await.1, "mine\n640\n", "the mode stays");
    // A link stays a link, and what it leads to is replaced.
    assert_eq!(up("link.cfg").await.state, State::Done);
    assert_eq!(run(&l, &h, &format!("cat {dir}/real.cfg; readlink {dir}/link.cfg")).await.1, "mine\nreal.cfg\n");
    let t = up("folder.txt").await;
    assert_eq!(t.state, State::Failed);
    assert!(t.note.unwrap().contains("is a folder on"));

    // Private keys stay here, alone or somewhere in a folder.
    let key = l.core.paths.ssh_dir.join("id_ed25519");
    let t = transfer(&s, &files.upload(&[key], dir.clone(), OnConflict::Ask).unwrap()).await;
    assert!(t.state == State::Failed && t.note.as_ref().unwrap().contains("never sends private keys"), "{t:?}");
    let t = transfer(&s, &files.upload(std::slice::from_ref(&l.core.paths.ssh_dir), dir.clone(), OnConflict::Ask).unwrap()).await;
    assert!(t.state == State::Done && t.note.as_ref().unwrap().contains("private keys were left out"), "{t:?}");
    let sent = run(&l, &h, &format!("grep -rl 'PRIVATE KEY' {dir}; ls {dir}/.ssh")).await.1;
    assert!(sent.contains("id_ed25519.pub") && !sent.lines().any(|f| f == "id_ed25519" || f.contains('/')), "{sent}");

    // Cancelled halfway: nothing half-made is left.
    let big = l.core.paths.home.join("huge.bin");
    std::fs::File::create(&big).unwrap().set_len(3_000_000_000).unwrap();
    let id = files.upload(&[big], dir.clone(), OnConflict::Ask).unwrap();
    s.until("some of it to be sent", |e, _| e.iter().any(|e| matches!(e, Event::Transfer { transfer: t } if t.id == id && t.done > 1_000_000)).then_some(())).await;
    files.cancel(&id);
    assert_eq!(transfer(&s, &id).await.state, State::Cancelled);
    assert!(!run(&l, &h, &format!("ls -A {dir}")).await.1.contains("part"));
    // No room and no permission are said plainly.
    let t = transfer(&s, &files.upload(&[mine], "/root".into(), OnConflict::Ask).unwrap()).await;
    assert!(t.state == State::Failed && t.note.as_ref().unwrap().contains("permission"), "{t:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn editing_saves_back_but_never_over_someone_else() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.purpose(&h, Purpose::Files, trust);
    s.connected().await;
    let dir = scratch();
    run(&l, &h, &format!("mkdir {dir}; printf 'one\\n' > {dir}/n.conf; head -c 100 /dev/zero > {dir}/bin")).await;
    let files = l.core.session_files(&s.id).unwrap();
    let edits = l.core.paths.data_dir.join("edit");
    assert!(files.edit(&format!("{dir}/bin"), &edits).await.unwrap_err().message.contains("not a text file"));
    let local = files.edit(&format!("{dir}/n.conf"), &edits).await.unwrap();
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "one\n");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    std::fs::write(&local, "two\n").unwrap();
    let ended = |n: usize| move |e: &[Event], _: &str| {
        let ends: Vec<Transfer> = e.iter().filter_map(|e| match e { Event::Transfer { transfer: t } if matches!(t.state, State::Done | State::Failed) => Some(t.clone()), _ => None }).collect();
        ends.get(n).cloned()
    };
    assert_eq!(s.until("the save", ended(0)).await.state, State::Done);
    assert_eq!(run(&l, &h, &format!("cat {dir}/n.conf")).await.1, "two\n");
    run(&l, &h, &format!("sleep 1.1; echo someone else > {dir}/n.conf")).await;
    std::fs::write(&local, "three\n").unwrap();
    let t = s.until("the refusal", ended(1)).await;
    assert!(t.state == State::Failed && t.note.unwrap().contains("changed on the server"));
    assert_eq!(run(&l, &h, &format!("cat {dir}/n.conf")).await.1, "someone else\n");
}

async fn get(port: u16) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    c.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
    let mut s = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), c.read_to_string(&mut s)).await;
    s
}

async fn free_port() -> u16 {
    tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn ports_lead_where_they_should() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let save = async |f: serde_json::Value| rpc::call(&l.core, "save_forward", f).await.map(|v| v["id"].as_str().unwrap().to_string());
    let port = free_port().await;
    let web = save(json!({ "hostId": h.id, "listenPort": port, "targetHost": "", "targetPort": 8099 })).await.unwrap();
    assert!(save(json!({ "hostId": h.id, "listenPort": 0, "targetPort": 1 })).await.is_err());
    assert!(save(json!({ "hostId": "gone", "listenPort": 1, "targetPort": 1 })).await.is_err());

    // It outlives the terminal it shares a connection with.
    let term = l.open(&h, trust);
    term.connected().await;
    let f = l.purpose(&h, Purpose::Forward { id: web.clone() }, silent);
    f.connected().await;
    l.core.close_session(&term.id);
    term.closed().await;
    for _ in 0..3 {
        assert!(get(port).await.contains("hello from the inside"));
    }
    f.until("the count", |e, _| e.iter().any(|e| matches!(e, Event::Forward { status } if status.total == 3 && status.open == 0)).then_some(())).await;
    // The port is taken now, and says so.
    let e = l.purpose(&h, Purpose::Forward { id: web }, silent).failed().await;
    assert!(e.code == Code::Conflict && e.message.contains("already in use"));
    l.core.close_session(&f.id);
    f.closed().await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());

    // Nothing at the far end.
    let dead = save(json!({ "hostId": h.id, "listenPort": free_port().await, "targetPort": 4 })).await.unwrap();
    let dead_port = l.core.store.read(|db| db.forwards.iter().find(|f| f.id == dead).unwrap().listen_port);
    let f = l.purpose(&h, Purpose::Forward { id: dead }, trust);
    f.connected().await;
    assert_eq!(get(dead_port).await, "");
    f.until("why", |e, _| e.iter().any(|e| matches!(e, Event::Forward { status } if status.problem.as_ref().is_some_and(|p| p.contains("Nothing answered")))).then_some(())).await;

    // SOCKS, by a name only the server knows.
    let socks = free_port().await;
    let id = save(json!({ "hostId": h.id, "kind": "dynamic", "listenPort": socks })).await.unwrap();
    let f = l.purpose(&h, Purpose::Forward { id }, trust);
    f.connected().await;
    let out = tokio::process::Command::new("curl").args(["-s", "--max-time", "5", "-x", &format!("socks5h://127.0.0.1:{socks}"), "http://localhost:8099/"]).output().await.unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello from the inside\n");

    // From the server back to this side.
    let ours = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let back = ours.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = ours.accept().await {
            let _ = c.write_all(b"hello from the Mac").await;
        }
    });
    let there = 20_000 + (std::process::id() % 20_000) as u16;
    let id = save(json!({ "hostId": h.id, "kind": "remote", "listenPort": there, "targetHost": "127.0.0.1", "targetPort": back })).await.unwrap();
    let f = l.purpose(&h, Purpose::Forward { id }, trust);
    f.connected().await;
    assert_eq!(run(&l, &h, &format!("nc -w 3 localhost {there} </dev/null")).await.1, "hello from the Mac");
    l.core.close_session(&f.id);
    f.closed().await;
    assert_ne!(run(&l, &h, &format!("nc -w 3 localhost {there} </dev/null")).await.0, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_key_is_installed_proven_and_replaced() {
    let l = lab();
    // The `locked` account has no keys. Its password is not known, so tester's own file is used,
    // with a comment that no other test looks for.
    let made = |name: &str| {
        let ssh = &l.core.paths.ssh_dir;
        assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"]).arg(ssh.join(name)).status().unwrap().success());
        l.core.rescan_keys().unwrap();
        l.key(name).unwrap()
    };
    let (one, two) = (made("fresh_one"), made("fresh_two"));
    let h = l.host(l.profile(2201, None));
    let put = |key: &str, replaces: Option<&str>| Purpose::Install { key_id: key.into(), replaces: replaces.map(Into::into) };
    let s = l.purpose(&h, put(&one, None), then_type(&[PASS], false));
    let installed = |e: &[Event], _: &str| e.iter().find_map(|e| if let Event::Installed { added, removed } = e { Some((*added, *removed)) } else { None });
    assert_eq!(s.until("installing", installed).await, (true, 0));
    s.closed().await;
    let auth = || l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).map(|x| (x.profiles[0].auth, x.profiles[0].key_id.clone()))).unwrap();
    assert_eq!(auth(), (AuthMethod::Key, Some(one.clone())));
    let t = l.open(&h, silent);
    assert_eq!(t.connected().await.signed_in_with, "key fresh_one");
    // Again changes nothing.
    let s = l.purpose(&h, put(&one, None), silent);
    assert_eq!(s.until("installing", installed).await, (false, 0));
    // Replaced: the new one works, the old one is gone, everyone else's keys are still there.
    let s = l.purpose(&h, put(&two, Some(&one)), silent);
    assert_eq!(s.until("replacing", installed).await, (true, 1));
    assert_eq!(auth().1, Some(two.clone()));
    let e = l.open_with(&l.host(l.profile(2206, Some("fresh_one"))), None, true, trust).failed().await;
    assert_eq!(e.code, Code::AuthFailed);
    l.open(&l.host(l.profile(2206, Some("id_ed25519"))), trust).connected().await;

    // A server that takes no keys: the key goes in, does not work, and the host is not switched.
    let h2 = l.host(l.profile(2202, None));
    let s = l.purpose(&h2, put(&one, None), then_type(&[PASS], false));
    let e = s.failed().await;
    assert!(e.message.contains("did not work"), "{e:?}");
    let p = l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h2.id).unwrap().profiles[0].clone());
    assert_eq!((p.auth, p.key_id), (AuthMethod::Password, None));
    // Leave the account as it was.
    assert_eq!(run(&l, &h, "sed -i '/fresh_one$/d;/fresh_two$/d' ~/.ssh/authorized_keys; grep -c . ~/.ssh/authorized_keys").await.1, "6\n");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn tmux_survives_a_lost_connection() {
    let l = lab();
    let mut p = l.profile(2201, Some("id_ed25519"));
    p.advanced.tmux = true;
    p.advanced.startup_command = "echo \"it's $((40+2))\"; printf 'started\\n' >> ~/tmux-starts".into();
    let h = l.host(p);
    let slot = 100 + (std::process::id() % 900) as u16;
    let open = |script: fn(&Question) -> Answer| l.request(OpenRequest { host_id: h.id.clone(), cols: 90, rows: 25, slot, ..Default::default() }, true, script);
    let s = open(trust);
    s.connected().await;
    s.sees("it's 42").await;
    s.type_in("MARK=still-$((3*7))\n").await;
    // Hang up, open it again, and the same shell is there.
    tokio::time::sleep(Duration::from_millis(500)).await;
    l.core.close_session(&s.id);
    let s = open(silent);
    s.connected().await;
    s.type_in("clear; echo \"[$MARK]\"\n").await;
    s.sees("[still-21]").await;
    s.type_in("clear; echo \"<$(wc -l < ~/tmux-starts)>\"; tmux display -p '#S'\n").await;
    s.sees("<1>").await;
    s.sees(&format!("patchbay-{slot}")).await;
    s.type_in("rm ~/tmux-starts; tmux kill-session\n").await;
    s.closed().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn panes_commands_status_and_containers_share_one_sign_in() {
    let l = lab();
    let h = l.host(l.profile(2201, None));
    let first = l.open(&h, then_type(&[PASS], false));
    first.connected().await;
    // Everything below would ask for the password if it signed in again.
    let pane = l.purpose(&h, Purpose::Shell, silent);
    pane.connected().await;
    let stats = l.purpose(&h, Purpose::Stats { every: None }, silent);
    let got = stats.until("two readings", |e, _| e.iter().find_map(|e| match e { Event::Stats { stats } if stats.cpu.is_some() => Some(stats.clone()), _ => None })).await;
    assert!(got.cores > 0 && got.memory_total > got.memory_used && got.memory_used > 0 && got.uptime_secs > 0, "{got:?}");
    assert_eq!((got.gpus.len(), got.gpus[0].percent, got.gpus[1].memory_used), (2, Some(87.0), Some(1024 * 1024 * 1024)));

    let list = rpc::call(&l.core, "containers", json!({ "id": first.id })).await.unwrap();
    assert_eq!((list[0]["name"].as_str(), list[0]["running"].as_bool(), list[1]["name"].as_str()), (Some("web"), Some(true), Some("old-job")));
    let id = list[0]["id"].as_str().unwrap().to_string();
    let inside = l.purpose(&h, Purpose::Container { id: id.clone(), logs: false }, silent);
    inside.sees("inside the container").await;
    inside.type_in("echo in-$((5*5)); exit 3\n").await;
    inside.sees("in-25").await;
    assert_eq!(inside.closed().await.0, Some(3));
    let logs = l.purpose(&h, Purpose::Container { id: id.clone(), logs: true }, silent);
    logs.sees("favicon.ico 404").await;
    rpc::call(&l.core, "container_action", json!({ "id": first.id, "container": id, "action": "stop" })).await.unwrap();
    let list = rpc::call(&l.core, "containers", json!({ "id": first.id })).await.unwrap();
    assert_eq!(list[0]["running"], json!(false));
    rpc::call(&l.core, "container_action", json!({ "id": first.id, "container": id, "action": "start" })).await.unwrap();
    assert!(rpc::call(&l.core, "container_action", json!({ "id": first.id, "container": "$(id)", "action": "stop" })).await.is_err());

    let (status, text) = run(&l, &h, "echo out; echo err >&2; tty; cat; exit 4").await;
    assert_eq!(status, Some(4));
    assert!(text.contains("out") && text.contains("err") && text.contains("not a tty"));

    // The first one closes, and the others carry on.
    l.core.close_session(&first.id);
    first.closed().await;
    pane.type_in("echo pane-$((6*6)); who am i; ps -o comm= -p $PPID\n").await;
    pane.sees("pane-36").await;
    // More than the server allows on one connection: it asks to sign in again instead of failing.
    let many: Vec<Live> = (0..12).map(|_| l.purpose(&h, Purpose::Shell, then_type(&[PASS], false))).collect();
    for s in &many {
        s.connected().await;
    }
    l.core.close_all().await;
    assert_eq!(l.core.open_sessions(), 0);
    let left = l.host(l.profile(2201, Some("id_ed25519")));
    assert_eq!(run(&l, &left, "sleep 0.5; pgrep -fc 'nvidia-smi --query'").await.1.trim(), "0", "the status script ends with its channel");
}

#[cfg(unix)] // Windows has no nc. How it starts and ends these is tested in session/connect.rs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_proxy_command_is_agreed_to_first() {
    let l = lab();
    let mut p = l.profile(2201, Some("id_ed25519"));
    p.proxy_command = "/usr/bin/nc %h %p".into();
    let h = l.host(p.clone());
    let e = l.open(&h, trust).failed().await;
    assert_eq!(e.code, Code::NotAllowed);
    assert!(l.os.asked.lock().unwrap()[0].contains("/usr/bin/nc %h %p"));
    assert_eq!(l.known_hosts(), "");
    l.os.yes.store(true, Ordering::Relaxed);
    let s = l.open(&h, trust);
    s.connected().await;
    l.open(&h, silent).connected().await;
    assert_eq!(l.os.asked.lock().unwrap().len(), 2, "asked once, then remembered");
    // Another command is another question.
    p.proxy_command = "echo nope >&2; exit 1 #".into();
    let e = l.open(&l.host(p.clone()), trust).failed().await;
    assert_eq!(l.os.asked.lock().unwrap().len(), 3);
    assert!(e.message.contains("did not lead to an SSH server"), "{e:?}");
    p.jumps = vec![Jump::Host { host_id: h.id.clone(), profile_id: None }];
    let both: Host = serde_json::from_value(json!({ "name": "both", "profiles": [p] })).unwrap();
    assert!(l.core.save_host(both, Default::default()).is_err());
    // It works as the first machine on the way to another.
    let mut inner = l.profile(2299, Some("lab_ecdsa"));
    inner.jumps = vec![Jump::Host { host_id: h.id.clone(), profile_id: None }];
    assert_eq!(l.open(&l.host(inner), trust).connected().await.hops, 2);
    l.core.close_all().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let left = Command::new("pgrep").args(["-f", "/usr/bin/nc 127.0.0.1 2201"]).output().unwrap();
    assert!(left.stdout.is_empty(), "no proxy is left running");
}

#[cfg(unix)] // Windows' agent is a system service, so there is no way to start one just for a test.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn the_agent_is_lent_only_where_asked() {
    let d = tempfile::tempdir().unwrap();
    let sock = d.path().join("a");
    let mut agent = Command::new("ssh-agent").args(["-D", "-a", sock.to_str().unwrap()]).stdout(std::process::Stdio::null()).spawn().unwrap();
    while !sock.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let l = lab_with(Agent { socket: Some(sock) });
    let k = l.core.key(&l.key("team_rsa").unwrap()).unwrap();
    l.core.agent.add(&l.core.unlock_key(&k, None).await.unwrap()).await.unwrap();
    let mut p = l.profile(2201, Some("id_ed25519"));
    let plain = l.open(&l.host(p.clone()), trust);
    plain.connected().await;
    plain.type_in("echo \"sock[$SSH_AUTH_SOCK]\"\n").await;
    plain.sees("sock[]").await;
    p.advanced.forward_agent = true;
    let s = l.open(&l.host(p), trust);
    s.connected().await;
    s.type_in("ssh-add -l; ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -p 2206 localhost 'echo onward-$((8*8))'\n").await;
    s.sees(k.fingerprint.as_ref().unwrap()).await;
    s.sees("onward-64").await;
    agent.kill().unwrap();
    agent.wait().unwrap();
}

/// A program on the server reaches this Mac's display with the display's own password, which the
/// server never sees. A real X server, on the test machine, answers one as well.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn windows_from_the_server_are_shown_here() {
    let l = lab();
    let dir = tempfile::tempdir().unwrap();
    let real = "0123456789abcdef0123456789abcdef";
    let entry = |display: &str| {
        let data: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&real[i * 2..i * 2 + 2], 16).unwrap()).collect();
        let mut out = 65535u16.to_be_bytes().to_vec();
        for f in [b"", display.as_bytes(), b"MIT-MAGIC-COOKIE-1", &data[..]] {
            out.extend((f.len() as u16).to_be_bytes());
            out.extend(f);
        }
        out
    };
    let authority = dir.path().join("authority");
    // X servers for Windows listen on a port, the others on a socket.
    #[cfg(windows)]
    let (screen, name) = {
        let screen = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let number = screen.local_addr().unwrap().port() - 6000;
        (screen, format!("localhost:{number}"))
    };
    #[cfg(unix)]
    let name = dir.path().join("screen:0").to_str().unwrap().to_owned();
    #[cfg(unix)]
    let screen = tokio::net::UnixListener::bind(&name).unwrap();
    let number = name.rsplit(':').next().unwrap();
    std::fs::write(&authority, [entry(number), entry("87")].concat()).unwrap();
    let mut p = l.profile(2201, Some("id_ed25519"));

    // Not asked for, so nothing is lent.
    let s = l.open(&l.host(p.clone()), trust);
    s.connected().await;
    s.type_in("echo \"display[$DISPLAY]\"\n").await;
    s.sees("display[]").await;

    p.advanced.forward_x11 = true;
    let h = l.host(p);
    let s = l.open(&h, trust);
    s.connected().await;
    let needs = if cfg!(windows) { "VcXsrv" } else { "XQuartz" };
    s.until("a word about what is missing", |e, _| e.iter().any(|e| matches!(e, Event::Notice { message } if message.contains(needs))).then_some(())).await;

    *l.os.display.lock().unwrap() = Display::parse(&name, Some(authority.clone()));
    let s = l.open(&h, trust);
    s.connected().await;
    s.type_in("echo real-$(xauth list | grep -c 0123456789abcdef); xdpyinfo; echo over-$((3*3))\n").await;
    let (mut program, _) = tokio::time::timeout(Duration::from_secs(10), screen.accept()).await.expect("a program came").unwrap();
    let mut hello = [0; 48];
    program.read_exact(&mut hello).await.unwrap();
    assert_eq!((hello[0], &hello[12..30], hello[32], hello[47]), (b'l', &b"MIT-MAGIC-COOKIE-1"[..], 0x01, 0xef));
    drop(program);
    s.sees("over-9").await;
    s.sees("real-0\r\n").await; // The real password is nowhere on the server.
    // With another password nothing gets through.
    s.type_in("xauth add $DISPLAY . 00000000000000000000000000000000; xdpyinfo; echo done-$((5*5))\n").await;
    s.sees("done-25").await;
    assert!(tokio::time::timeout(Duration::from_millis(300), screen.accept()).await.is_err(), "turned away");

    *l.os.display.lock().unwrap() = Display::parse("localhost:87", Some(authority));
    let s = l.open(&h, trust);
    s.connected().await;
    s.type_in("xdpyinfo | grep dimensions\n").await;
    s.sees("640x480 pixels").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn saved_secrets_wait_for_the_owner() {
    let l = lab();
    let h = l.host(l.profile(2201, None));
    l.open(&h, then_type(&[PASS], true)).connected().await;
    assert!(l.core.set_touch_id(true).await.is_err());
    l.os.yes.store(true, Ordering::Relaxed);
    l.core.set_touch_id(true).await.unwrap();
    // The window cannot switch it off by saving settings.
    let mut settings = serde_json::to_value(l.core.store.read(|db| db.settings.clone())).unwrap();
    settings["touchId"] = false.into();
    settings["localTerminal"] = true.into();
    rpc::call(&l.core, "save_settings", settings).await.unwrap();
    assert!(l.core.store.read(|db| db.settings.touch_id && !db.settings.local_terminal));
    // Fresh from the check just made, then asked again in a new start of the app.
    l.open(&h, silent).connected().await;
    let again = patchbay_core::Core::new(l.core.paths.clone(), l.core.secrets.clone(), Agent::default(), l.os.clone()).unwrap();
    l.os.yes.store(false, Ordering::Relaxed);
    assert_eq!(again.saved_secret(&password_account(&h.id, &h.profiles[0].id)).await.unwrap_err().code, Code::NotAllowed);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn the_password_is_entered_where_sudo_asks() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let account = password_account(&h.id, &h.profiles[0].id);
    let saved = || l.core.store.read(|db| db.hosts[0].profiles[0].has_saved_password);
    let s = l.open(&h, trust);
    s.connected().await;
    // Nothing is saved for a host that signs in with a key.
    assert_eq!(l.core.enter_password(&s.id, None).await.unwrap_err().code, Code::NotFound);
    s.type_in("sudo -k; sudo echo one-$((6*7))\n").await;
    s.sees("password for tester:").await;
    for bad in ["", "two\nlines", "ctrl\u{3}c"] {
        assert_eq!(l.core.enter_password(&s.id, Some(secret(bad))).await.unwrap_err().code, Code::Invalid);
    }
    // A wrong one is not kept.
    l.core.enter_password(&s.id, Some(secret("not it"))).await.unwrap();
    s.sees("try again").await;
    l.core.keep_password(&s.id, false).unwrap();
    l.core.keep_password(&s.id, true).unwrap();
    assert!(!saved() && l.core.secrets.get(&account).unwrap().is_none());
    l.core.enter_password(&s.id, Some(secret(PASS))).await.unwrap();
    s.sees("one-42").await;
    assert!(!saved(), "not before the server was seen to accept it");
    l.core.keep_password(&s.id, true).unwrap();
    assert!(saved());
    // From now on the saved one does it.
    s.type_in("sudo -k; sudo echo two-$((6*7))\n").await;
    s.until("second prompt", |_, t| (t.matches("password for tester:").count() == 3).then_some(())).await;
    l.core.enter_password(&s.id, None).await.unwrap();
    s.sees("two-42").await;
    assert!(!String::from_utf8_lossy(&s.rec.text.lock().unwrap()).contains(PASS), "the server does not show it");
    // Touch ID guards this way too.
    l.os.yes.store(true, Ordering::Relaxed);
    l.core.set_touch_id(true).await.unwrap();
    l.core.enter_password(&s.id, None).await.unwrap();
    // Only a terminal on the host itself has an account to enter.
    let other = l.purpose(&h, Purpose::Run { command: "sleep 5".into() }, silent);
    other.connected().await;
    assert_eq!(l.core.enter_password(&other.id, None).await.unwrap_err().code, Code::NotFound);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_on_this_computer() {
    let l = lab();
    let open = || l.request(OpenRequest { purpose: Purpose::Local, cols: 91, rows: 27, ..Default::default() }, true, silent);
    assert_eq!(open().failed().await.code, Code::NotAllowed);
    l.os.yes.store(true, Ordering::Relaxed);
    // A shell with many plugins drops what is typed before it has started.
    let ready = async |s: &Live| {
        s.connected().await;
        let since = std::time::Instant::now();
        s.until("the shell", |_, t| (t.contains("[?2004h") || (!t.is_empty() && since.elapsed() > Duration::from_secs(4))).then_some(())).await;
    };
    let s = open();
    ready(&s).await;
    s.type_in("stty size; echo \"$TERM in $PWD\"; exec sh -c 'echo local-$((9*9)); exit 6'\n").await;
    s.sees("27 91").await;
    s.sees("local-81").await;
    assert_eq!(s.closed().await, (Some(6), false));
    let s = open();
    ready(&s).await;
    s.type_in("echo pid-$$-\n").await;
    let pid = s.until("pid", |_, t| t.split("pid-").skip(1).filter_map(|x| x.split_once('-')).map(|x| x.0.to_string()).find(|x| x.parse::<u32>().is_ok())).await;
    l.core.close_session(&s.id);
    assert_eq!(s.closed().await, (None, true));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success(), "the shell ends with its tab");
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_on_this_computer() {
    let l = lab();
    let open = async || {
        let s = l.request(OpenRequest { purpose: Purpose::Local, cols: 91, rows: 27, ..Default::default() }, true, silent);
        s.connected().await;
        // Windows first asks where the cursor is, which a real terminal answers by itself.
        s.sees("\u{1b}[6n").await;
        s.type_in("\u{1b}[1;1R").await;
        s
    };
    assert_eq!(l.request(OpenRequest { purpose: Purpose::Local, cols: 91, rows: 27, ..Default::default() }, true, silent).failed().await.code, Code::NotAllowed);
    l.os.yes.store(true, Ordering::Relaxed);
    let s = open().await;
    s.type_in("echo \"local-$(9*9)-$($Host.UI.RawUI.WindowSize.Width)\"\r").await;
    s.sees("local-81-91").await;
    s.type_in("exit 6\r").await;
    assert_eq!(s.closed().await, (Some(6), false));
    // Closing the tab ends the shell, even in the middle of a flood of output.
    let s = open().await;
    s.type_in("echo \"pid-$PID-\"; while (1) { 'x' * 80 }\r").await;
    let pid = s.until("pid", |_, t| t.split("pid-").skip(1).filter_map(|x| x.split_once('-')).map(|x| x.0.to_string()).find(|x| x.parse::<u32>().is_ok())).await;
    l.core.close_session(&s.id);
    assert_eq!(s.closed().await, (None, true));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let left = Command::new("tasklist").args(["/nh", "/fi", &format!("PID eq {pid}")]).output().unwrap();
    assert!(!String::from_utf8_lossy(&left.stdout).contains(&pid), "the shell ends with its tab");
}

/// The program has to have run for a minute, so right after the server has started this takes that long.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn programs_that_have_run_for_a_while() {
    let l = lab();
    let mut p = l.profile(2201, Some("id_ed25519"));
    p.username = "keeper".into();
    let h = l.host(p);
    let s = l.purpose(&h, Purpose::Stats { every: Some(1) }, trust);
    let find = |e: &[Event]| {
        e.iter().rev().find_map(|e| match e {
            Event::Stats { stats } => stats.programs.clone(),
            _ => None,
        })
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(80);
    let found = loop {
        let now = s.until("a reading", |e, _| find(e)).await;
        if !now.is_empty() || std::time::Instant::now() > end {
            break now;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    };
    assert_eq!(found.iter().map(|p| p.command.as_str()).collect::<Vec<_>>(), ["python train.py infinity"], "only what someone may wait for");
    assert!(found[0].secs >= 60 && found[0].pid > 1);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn who_can_get_in() {
    use patchbay_core::session::access::Access;
    let l = lab();
    let mut p = l.profile(2201, Some("id_ed25519"));
    p.username = "keeper".into();
    let h = l.host(p);
    let ask = async |remove: Option<&str>, restore: Option<&str>| -> std::result::Result<Access, patchbay_core::AppError> {
        let s = l.purpose(&h, Purpose::Access { remove: remove.map(Into::into), restore: restore.map(Into::into) }, trust);
        s.until("an answer", |e, _| {
            e.iter().find_map(|e| match e {
                Event::Access { access } => Some(Ok(access.clone())),
                Event::Failed { error, .. } => Some(Err(error.clone())),
                _ => None,
            })
        })
        .await
    };
    let print = |name: &str| l.core.store.read(|db| db.keys.iter().find(|k| k.name == name).unwrap().fingerprint.clone().unwrap());
    let has = |a: &Access, f: &str| a.keys.iter().any(|k| k.fingerprint == f);
    let before = ask(None, None).await.unwrap();
    assert_eq!(before.used.as_ref(), Some(&print("id_ed25519")));
    let rsa = before.keys.iter().find(|k| k.fingerprint == print("team_rsa")).unwrap();
    assert_eq!((rsa.algorithm.as_str(), rsa.bits, rsa.comment.as_str(), rsa.last_from.as_deref()), ("RSA", Some(3072), "team rsa", Some("10.0.0.4")));
    let lab_key = before.keys.iter().find(|k| k.fingerprint == print("lab_ecdsa")).unwrap();
    assert!(lab_key.last_used.is_none() && before.log_since.is_some(), "another user signed in with that one");
    // Somebody else's key, with a limit on it.
    let id = rpc::call(&l.core, "generate_key", json!({ "fileName": "someone", "kind": "ed25519", "comment": "gone@elsewhere", "name": "someone" })).await.unwrap();
    let line = std::fs::read_to_string(l.core.paths.ssh_dir.join("someone.pub")).unwrap_or_else(|_| panic!("{id}"));
    let line = format!("from=\"10.9.*\",no-pty {}", line.trim());
    let added = ask(None, Some(&line)).await.unwrap();
    let theirs = print("someone");
    let k = added.keys.iter().find(|k| k.fingerprint == theirs).unwrap();
    assert_eq!((k.limits.as_str(), k.comment.as_str(), k.line.as_str()), ("from=\"10.9.*\",no-pty", "gone@elsewhere", line.as_str()));
    // It is remembered, for when nothing is connected.
    assert_eq!(l.core.store.read(|db| db.access.clone()), std::slice::from_ref(&added));
    let gone = ask(Some(&theirs), None).await.unwrap();
    assert_eq!(gone.keys, before.keys, "nothing else has changed");
    assert_eq!(ask(Some(&theirs), None).await.unwrap_err().code, Code::NotFound);
    // Nobody locks themselves out.
    let e = ask(Some(&print("id_ed25519")), None).await.unwrap_err();
    assert!(e.message.contains("so it stays"), "{e:?}");
    assert!(ask(None, Some("rm -rf /")).await.is_err() && ask(None, Some("-----BEGIN OPENSSH PRIVATE KEY-----")).await.is_err());
    assert!(has(&ask(None, None).await.unwrap(), &print("id_ed25519")));
    l.core.delete_host(&h.id).unwrap();
    assert!(l.core.store.read(|db| db.access.is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_moves_to_another_computer() {
    let a = lab();
    let gate = a.host(a.profile(2201, Some("locked_ed25519")));
    let mut p = a.profile(2299, None);
    p.jumps = vec![Jump::Host { host_id: gate.id.clone(), profile_id: None }];
    p.proxy_command = String::new();
    let inner = a.host(p);
    a.core.save_host(inner.clone(), [(inner.profiles[0].id.clone(), secret("hunter2 hunter2"))].into()).unwrap();
    rpc::call(&a.core, "save_forward", json!({ "hostId": gate.id, "listenPort": 8080, "targetPort": 80 })).await.unwrap();
    rpc::call(&a.core, "save_command", json!({ "name": "", "command": "uptime" })).await.unwrap();
    let sudo = [(gate.profiles[0].id.clone(), secret("root of all"))].into();
    a.core.save_host_with(gate.clone(), Default::default(), sudo).unwrap();
    let shop = SavedDatabase { host_id: gate.id.clone(), kind: DbKind::Postgres, username: "app".into(), database: "shop".into(), ..Default::default() };
    let shop = a.core.save_database(shop, Some(secret("pg secret"))).unwrap();
    let file: PathBuf = a.core.paths.home.join("b.patchbay");
    *a.os.save_to.lock().unwrap() = Some(file.clone());
    a.os.yes.store(true, Ordering::Relaxed);
    assert!(a.core.make_backup(secret("short"), true).await.is_err());
    a.core.make_backup(secret("a long passphrase"), true).await.unwrap().unwrap();
    let bytes = std::fs::read(&file).unwrap();
    for word in ["hunter2", "tester", "PRIVATE", "uptime", "root of all", "pg secret"] {
        assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word} is readable");
    }

    // The other computer has its own copy of the keys, under other ids.
    let b = lab();
    assert!(b.core.restore_backup(&file, secret("a wrong passphrase")).await.is_err());
    let done = b.core.restore_backup(&file, secret("a long passphrase")).await.unwrap();
    assert_eq!((done.hosts, done.kept, done.commands, done.passwords), (2, 0, 1, 3), "{done:?}");
    assert_eq!(done.missing_keys, Vec::<String>::new());
    let db = b.core.store.read(|db| (db.hosts.clone(), db.forwards.len(), db.keys.len()));
    assert_eq!((db.1, db.2), (1, a.core.store.read(|db| db.keys.len())), "keys are matched, not doubled");
    let g = db.0.iter().find(|h| h.id == gate.id).unwrap();
    assert_eq!(g.profiles[0].key_id, b.key("locked_ed25519"));
    let saved = b.core.secrets.get(&password_account(&inner.id, &inner.profiles[0].id)).unwrap();
    assert_eq!(saved.unwrap().as_str(), "hunter2 hunter2");
    let at = |account: String| b.core.secrets.get(&account).unwrap().map(|s| s.to_string());
    assert!(g.profiles[0].has_saved_sudo && at(sudo_account(&gate.id, &g.profiles[0].id)).as_deref() == Some("root of all"));
    assert_eq!(b.core.store.read(|db| db.databases.clone()), std::slice::from_ref(&shop));
    assert_eq!(at(database_account(&shop.id)).as_deref(), Some("pg secret"));
    // Twice changes nothing.
    let done = b.core.restore_backup(&file, secret("a long passphrase")).await.unwrap();
    assert_eq!((done.hosts, done.kept, done.commands), (0, 2, 0));
    assert_eq!(b.core.store.read(|db| db.databases.len()), 1);
    // Without the passwords, there are none in it.
    a.core.make_backup(secret("a long passphrase"), false).await.unwrap();
    let c = lab();
    let done = c.core.restore_backup(&file, secret("a long passphrase")).await.unwrap();
    assert!(done.passwords == 0 && c.core.store.read(|db| !db.hosts.iter().any(|h| h.profiles[0].has_saved_password || h.profiles[0].has_saved_sudo)));
    assert!(c.core.store.read(|db| db.databases.len() == 1 && !db.databases[0].has_saved_password));
    assert!(Path::new(&file).exists());
}
