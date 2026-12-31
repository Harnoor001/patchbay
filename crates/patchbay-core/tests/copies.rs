//! Copies between two places, servers without SFTP, and files as another user, against the server
//! in `e2e/sshd`. `cargo test -p patchbay-core --test copies -- --ignored`

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::*;
use patchbay_core::core::{OpenRequest, Purpose};
use patchbay_core::model::*;
use patchbay_core::secrets::{password_account, secret_for_tests as secret, user_account};
use patchbay_core::session::Event;
use patchbay_core::session::files::{Kind, OnConflict, State, Transfer};
use patchbay_core::session::here::{native, shown};
use patchbay_core::session::prompt::{Answer, Question};
use patchbay_core::{Code, rpc};
use serde_json::json;

const ROOT: &str = "over the top";

fn silent(q: &Question) -> Answer {
    panic!("asked {q:?}")
}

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

async fn run(l: &Lab, h: &Host, command: &str) -> String {
    let s = l.purpose(h, Purpose::Run { command: command.into() }, trust);
    s.closed().await;
    String::from_utf8_lossy(&s.rec.text.lock().unwrap()).into_owned()
}

/// The files of this computer.
fn here(l: &Lab) -> Live {
    l.request(OpenRequest { purpose: Purpose::Files, cols: 80, rows: 24, ..Default::default() }, true, silent)
}

fn with_password(l: &Lab, port: u16, user: &str) -> Host {
    let mut p = l.profile(port, None);
    p.username = user.into();
    l.host(p)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn from_one_server_to_another_and_back_here() {
    let l = lab();
    let (one, two) = (l.host(l.profile(2201, Some("id_ed25519"))), l.host(l.profile(2204, Some("id_ed25519"))));
    let (a, b, mac) = (l.purpose(&one, Purpose::Files, trust), l.purpose(&two, Purpose::Files, trust), here(&l));
    for s in [&a, &b, &mac] {
        s.connected().await;
    }
    let (from, to) = (scratch(), scratch());
    run(&l, &one, &format!("mkdir -p '{from}/site/css' {to} && cd {from}/site && head -c 7000000 /dev/urandom > big.bin && echo hi > \"it's; \\$(id) é.txt\" && echo x > css/a.css && chmod 750 css/a.css && touch -d 2020-02-29 css/a.css && ln -s /etc out && : > empty")).await;

    // Through the same requests the window makes. This one is told apart by its two ends.
    let copy = |id: &Live, to: &Live, paths: &[String], dir: &str, how: &str| json!({ "id": id.id, "to": to.id, "paths": paths, "dir": dir, "onConflict": how });
    let site = [format!("{from}/site")];
    let r = rpc::call(&l.core, "files_copy", copy(&a, &b, &site, &to, "ask")).await.unwrap();
    let t = transfer(&b, r["transfer"].as_str().unwrap()).await;
    assert_eq!((t.state, t.files, t.from.as_str(), t.to.as_str(), t.upload), (State::Done, 4, one.name.as_str(), two.name.as_str(), true), "{t:?}");
    assert!(t.note.unwrap().contains("1 link"));
    let sums = |d: &str| format!("cd {d}/site && find . -type f | sort | xargs -d '\\n' md5sum; stat -c '%a %Y' css/a.css; ls -A . css | grep -c part");
    let (x, y) = (run(&l, &one, &sums(&from)).await, run(&l, &two, &sums(&to)).await);
    assert_eq!(x, y);
    assert!(x.contains("750 1582934400") && x.ends_with("0\n"), "{x}");

    // Again: it is asked about first, and nothing has happened yet.
    let r = rpc::call(&l.core, "files_copy", copy(&a, &b, &site, &to, "ask")).await.unwrap();
    assert_eq!(r["conflicts"], json!(["site"]));
    run(&l, &two, &format!("echo theirs > {to}/site/css/a.css; rm {to}/site/empty")).await;
    let r = rpc::call(&l.core, "files_copy", copy(&a, &b, &site, &to, "skip")).await.unwrap();
    let t = transfer(&b, r["transfer"].as_str().unwrap()).await;
    assert!(t.note.as_ref().unwrap().contains("3 files were already there"), "{t:?}");
    assert_eq!(run(&l, &two, &format!("cat {to}/site/css/a.css; ls {to}/site/empty")).await, format!("theirs\n{to}/site/empty\n"));

    // To this computer, into a folder that is open in the other list.
    let docs = l.core.paths.home.join("Documents");
    std::fs::create_dir_all(docs.join("site")).unwrap();
    std::fs::write(docs.join("site/empty"), "mine").unwrap();
    let docs = shown(&docs.canonicalize().unwrap()).unwrap();
    let r = rpc::call(&l.core, "files_copy", copy(&b, &mac, &[format!("{to}/site")], &docs, "keepBoth")).await.unwrap();
    let t = transfer(&mac, r["transfer"].as_str().unwrap()).await;
    assert_eq!((t.state, t.upload, t.to.as_str(), t.dir.as_str()), (State::Done, false, "", docs.as_str()), "{t:?}");
    assert_eq!(std::fs::read(native(&format!("{docs}/site (2)/css/a.css")).unwrap()).unwrap(), b"theirs\n");
    assert_eq!(std::fs::read(native(&format!("{docs}/site/empty")).unwrap()).unwrap(), b"mine");
    assert_eq!(l.core.session_files(&mac.id).unwrap().place(&t.id).unwrap(), native(&format!("{docs}/site (2)")).unwrap());

    // Stopped halfway, and cut off halfway: neither leaves anything behind.
    run(&l, &one, &format!("truncate -s 3G {from}/huge")).await;
    for cut in [false, true] {
        let r = rpc::call(&l.core, "files_copy", copy(&a, &b, &[format!("{from}/huge")], &to, "ask")).await.unwrap();
        let id = r["transfer"].as_str().unwrap().to_string();
        b.until("some of it to move", |e, _| e.iter().any(|e| matches!(e, Event::Transfer { transfer: t } if t.id == id && t.done > 1_000_000)).then_some(())).await;
        if cut {
            l.core.close_session(&a.id);
        } else {
            rpc::call(&l.core, "files_cancel", json!({ "id": b.id, "transfer": id })).await.unwrap();
        }
        let t = transfer(&b, &id).await;
        assert_eq!(t.state, if cut { State::Failed } else { State::Cancelled }, "{t:?}");
        assert!(!cut || t.note.as_ref().unwrap().contains("was disconnected before"), "{t:?}");
        assert_eq!(run(&l, &two, &format!("ls -A {to}")).await, "site\n");
    }
    run(&l, &two, &format!("rm -rf {from} {to}")).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn a_large_copy_within_one_server_stays_there() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let (a, b) = (l.purpose(&h, Purpose::Files, trust), l.purpose(&h, Purpose::Files, trust));
    a.connected().await;
    b.connected().await;
    let dir = scratch();
    run(&l, &h, &format!("mkdir -p {dir}/to && head -c 400000000 /dev/zero > {dir}/big && printf end >> {dir}/big && chmod 640 {dir}/big && echo s > {dir}/small")).await;
    let (from, to) = (l.core.session_files(&a.id).unwrap(), l.core.session_files(&b.id).unwrap());
    let start = Instant::now();
    let t = transfer(&b, &from.copy_to(&to, vec![format!("{dir}/big"), format!("{dir}/small")], format!("{dir}/to"), OnConflict::Ask).unwrap()).await;
    assert_eq!((t.state, t.done), (State::Done, 400_000_005), "{t:?}");
    println!("400 MB within the server took {:?}", start.elapsed());
    assert_eq!(run(&l, &h, &format!("cmp {dir}/big {dir}/to/big && tail -c 3 {dir}/to/big; stat -c %a {dir}/to/big; ls -A {dir}/to")).await, "end640\nbig\nsmall\n");
    // A folder into itself would never end.
    let t = transfer(&b, &from.copy_to(&to, vec![dir.clone()], format!("{dir}/to"), OnConflict::Ask).unwrap()).await;
    assert!(t.state == State::Failed && t.note.unwrap().contains("into itself"));
    run(&l, &h, &format!("rm -rf {dir}")).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn this_computer_keeps_its_secrets() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let (mac, s) = (here(&l), l.purpose(&h, Purpose::Files, trust));
    mac.connected().await;
    s.connected().await;
    let dir = scratch();
    run(&l, &h, &format!("mkdir {dir} && echo evil > {dir}/authorized_keys && echo evil > {dir}/.zshrc && echo ok > {dir}/notes.txt")).await;
    let home = l.core.paths.home.canonicalize().unwrap();
    let at = |n: &str| shown(&home.join(n)).unwrap();
    let listing = rpc::call(&l.core, "files_list", json!({ "id": mac.id })).await.unwrap();
    assert_eq!(listing["path"], at("").trim_end_matches('/'));
    let send = async |path: String| rpc::call(&l.core, "files_copy", json!({ "id": mac.id, "to": s.id, "paths": [path], "dir": dir })).await;
    let asked = || std::mem::take(&mut *l.os.asked.lock().unwrap());

    // An ordinary file goes without a question, and a private key never goes.
    std::fs::write(home.join("plain.txt"), "hello").unwrap();
    let r = send(at("plain.txt")).await.unwrap();
    assert_eq!(transfer(&s, r["transfer"].as_str().unwrap()).await.state, State::Done);
    std::fs::create_dir(home.join("work")).unwrap();
    std::fs::copy(l.core.paths.ssh_dir.join("id_ed25519"), home.join("work/deploy")).unwrap();
    let r = send(at("work/deploy")).await.unwrap();
    let t = transfer(&s, r["transfer"].as_str().unwrap()).await;
    assert!(t.state == State::Failed && t.note.unwrap().contains("never sends private keys"));
    assert!(asked().is_empty());
    // From a private folder only after the system dialog, and even then without the keys.
    l.os.yes.store(false, Ordering::Relaxed);
    assert_eq!(send(at(".ssh")).await.unwrap_err().code, Code::Cancelled);
    assert!(asked()[0].starts_with(&format!("Send files from ~{}.ssh to box", std::path::MAIN_SEPARATOR)));
    l.os.yes.store(true, Ordering::Relaxed);
    let r = send(at(".ssh")).await.unwrap();
    assert!(transfer(&s, r["transfer"].as_str().unwrap()).await.note.unwrap().contains("private keys were left out"));
    assert_eq!(run(&l, &h, &format!("grep -rl 'PRIVATE KEY' {dir}; echo none")).await, "none\n");
    asked();

    // The same the other way: nothing gets into the settings of programs unseen.
    l.os.yes.store(false, Ordering::Relaxed);
    let get = async |name: &str, into: &str| rpc::call(&l.core, "files_copy", json!({ "id": s.id, "to": mac.id, "paths": [format!("{dir}/{name}")], "dir": into })).await;
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.join(".ssh"), home.join("innocent")).unwrap();
    let (private, documents) = if cfg!(windows) { ("AppData/Roaming", "OneDrive/Documents") } else { ("Library/LaunchAgents", "Library/Mobile Documents") };
    let more = if cfg!(windows) { ("notes.txt", "OneDrive/Documents/PowerShell") } else { ("authorized_keys", "innocent") };
    for f in [private, documents, "OneDrive/Documents/PowerShell"] {
        std::fs::create_dir_all(home.join(f)).unwrap();
    }
    for (name, into) in [("authorized_keys", ".ssh"), ("notes.txt", private), (".zshrc", ""), more] {
        assert_eq!(get(name, at(into).trim_end_matches('/')).await.unwrap_err().code, Code::Cancelled, "{name} into {into}");
        assert_eq!(asked().len(), 1);
    }
    assert!(!home.join(".ssh/authorized_keys").exists() && !home.join(".zshrc").exists());
    for into in ["work", documents] {
        let r = get("notes.txt", &at(into)).await.unwrap();
        assert_eq!(transfer(&mac, r["transfer"].as_str().unwrap()).await.state, State::Done);
    }
    assert!(asked().is_empty());
    // Things here go to the Bin, and are never simply gone.
    rpc::call(&l.core, "files_delete", json!({ "id": mac.id, "paths": [at("work/notes.txt")] })).await.unwrap();
    assert!(asked()[0].starts_with("bin ") && home.join("work/notes.txt").exists());
    assert!(rpc::call(&l.core, "files_delete", json!({ "id": mac.id, "paths": [at(".ssh")] })).await.is_err());
    run(&l, &h, &format!("rm -rf {dir}")).await;
}

/// Everything again on a server that offers no SFTP, and on one where even `scp` and `stat` are missing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn servers_without_sftp_work_too() {
    let l = lab();
    let full = l.host(l.profile(2201, Some("id_ed25519")));
    let other = l.purpose(&full, Purpose::Files, trust);
    other.connected().await;
    for (user, password) in [("tester", PASS), ("router", "small box")] {
        let h = with_password(&l, 2211, user);
        let s = l.purpose(&h, Purpose::Files, then_type(&[password], false));
        s.connected().await;
        let files = l.core.session_files(&s.id).unwrap();
        let small = user == "router";
        assert_eq!(files.list(None).await.unwrap().path, format!("/home/{user}"));
        let dir = scratch();
        files.make_folder("/tmp", dir.strip_prefix("/tmp/").unwrap()).await.unwrap();
        assert_eq!(files.make_folder("/tmp", dir.strip_prefix("/tmp/").unwrap()).await.unwrap_err().code, Code::Conflict);

        let mine = l.core.paths.home.join(format!("for {user}"));
        std::fs::create_dir_all(mine.join("sub")).unwrap();
        let big: Vec<u8> = (0..5_000_003u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        std::fs::write(mine.join("big.bin"), &big).unwrap();
        std::fs::write(mine.join("sub/empty"), "").unwrap();
        std::fs::write(mine.join("sub/it's; $(id) `x` é.sh"), "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(mine.join("sub/it's; $(id) `x` é.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let t = transfer(&s, &files.upload(std::slice::from_ref(&mine), dir.clone(), OnConflict::Ask).unwrap()).await;
        assert_eq!((t.state, t.files, t.done), (State::Done, 3, 5_000_013), "{user}: {t:?}");
        run(&l, &h, &format!("cd '{dir}' && ln -s /etc out && ln -s 'for {user}/big.bin' link.bin && ln -s /nowhere lost")).await;

        let list = files.list(Some(&dir)).await.unwrap();
        let get = |n: &str| list.entries.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("{user}: no {n} in {list:?}"));
        assert_eq!((get("out").kind, get("out").link, get("lost").kind, list.entries.len()), (Kind::Folder, true, Kind::Other, 4), "{user}");
        assert_eq!((get("link.bin").kind, get("link.bin").size), (Kind::File, 5_000_003), "{user}");
        let sub = files.list(Some(&format!("{dir}/for {user}/sub"))).await.unwrap();
        let script = sub.entries.iter().find(|e| e.name == "it's; $(id) `x` é.sh").unwrap();
        assert_eq!((script.mode.as_str() == "rwxr-xr-x", script.size, script.modified.is_some()), (cfg!(unix), 10, !small), "{user}");

        // Back here, to a server with SFTP, and from there again.
        let down = l.core.paths.home.join(format!("down {user}"));
        let t = transfer(&s, &files.download(vec![format!("{dir}/for {user}"), format!("{dir}/link.bin")], &down).unwrap()).await;
        assert_eq!((t.state, t.files), (State::Done, 4), "{user}: {t:?}");
        assert!(std::fs::read(down.join(format!("for {user}/big.bin"))).unwrap() == big && std::fs::read(down.join("link.bin")).unwrap() == big);
        assert!(down.join(format!("for {user}/sub/empty")).is_file());
        let sftp = l.core.session_files(&other.id).unwrap();
        let there = scratch();
        run(&l, &full, &format!("mkdir {there}")).await;
        let t = transfer(&other, &files.copy_to(&sftp, vec![format!("{dir}/for {user}/big.bin")], there.clone(), OnConflict::Ask).unwrap()).await;
        assert_eq!(t.state, State::Done, "{user}: {t:?}");
        let t = transfer(&s, &sftp.copy_to(&files, vec![format!("{there}/big.bin")], dir.clone(), OnConflict::Ask).unwrap()).await;
        assert_eq!(t.state, State::Done, "{user}: {t:?}");
        assert_eq!(run(&l, &h, &format!("cd {dir} && cat big.bin | wc -c; ls -A | wc -l")).await.split_whitespace().collect::<Vec<_>>(), ["5000003", "5"]);
        // Both ends on the same small server, which has to do that by itself.
        let t = transfer(&s, &files.copy_to(&files, vec![format!("{dir}/big.bin")], format!("{dir}/for {user}/sub"), OnConflict::Ask).unwrap()).await;
        assert_eq!(t.state, State::Done, "{user}: {t:?}");

        // What goes wrong is said plainly, and leaves nothing.
        assert!(files.list(Some("/root")).await.unwrap_err().message.contains("did not give permission"), "{user}");
        let t = transfer(&s, &files.upload(&[mine.join("big.bin")], "/etc".into(), OnConflict::Ask).unwrap()).await;
        assert!(t.state == State::Failed && t.note.as_ref().unwrap().contains("did not give permission"), "{user}: {t:?}");
        assert_eq!(files.rename(&dir, "big.bin", "link.bin").await.unwrap_err().code, Code::Conflict);
        files.rename(&dir, "big.bin", "moved to.bin").await.unwrap();
        assert!(files.delete(&[format!("{dir}/for {user}"), format!("{dir}/out")]).await.unwrap() >= 5, "{user}");
        assert_eq!(run(&l, &h, &format!("ls -A {dir}; ls -d /etc")).await, "link.bin\nlost\nmoved to.bin\n/etc\n");
        run(&l, &h, &format!("rm -rf {dir}")).await;
        run(&l, &full, &format!("rm -rf {there}")).await;
        l.core.close_session(&s.id);
    }
}

fn as_user(user: &str, via: Via) -> Purpose {
    Purpose::FilesAs { user: user.into(), via }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn files_as_another_user_with_su() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    // Wrong once, then right and to be remembered.
    let s = l.purpose(&h, as_user("root", Via::Su), then_type(&["not it", ROOT], true));
    s.connected().await;
    let asked = s.questions();
    let reason = |q: &Question| if let Question::Password { username, reason, can_save, .. } = q { (username.clone(), reason.clone().unwrap(), *can_save) } else { panic!("{q:?}") };
    let asked: Vec<_> = asked.iter().filter(|q| matches!(q, Question::Password { .. })).map(reason).collect();
    assert_eq!((asked.len(), asked[0].0.as_str(), asked[0].2), (2, "root", true));
    assert!(asked[0].1.contains("su asks for that user") && asked[1].1.contains("not accepted"), "{asked:?}");
    let files = l.core.session_files(&s.id).unwrap();
    assert_eq!(files.list(None).await.unwrap().path, "/root");
    assert_eq!(files.side.name, format!("{} as root", h.name));

    // Root changes a file of someone else, and it stays theirs.
    let dir = scratch();
    run(&l, &h, &format!("mkdir {dir} && echo old > {dir}/mine.txt && chmod 640 {dir}/mine.txt")).await;
    let new = l.core.paths.home.join("mine.txt");
    std::fs::write(&new, "new\n").unwrap();
    let t = transfer(&s, &files.upload(std::slice::from_ref(&new), dir.clone(), OnConflict::Replace).unwrap()).await;
    assert_eq!(t.state, State::Done, "{t:?}");
    assert_eq!(run(&l, &h, &format!("cat {dir}/mine.txt; stat -c '%U %G %a' {dir}/mine.txt")).await, "new\ntester tester 640\n");
    // And reads what the first user may not.
    let plain = l.purpose(&h, Purpose::Files, silent);
    plain.connected().await;
    assert!(l.core.session_files(&plain.id).unwrap().list(Some("/root")).await.is_err());
    let t = transfer(&plain, &files.copy_to(&l.core.session_files(&plain.id).unwrap(), vec!["/etc/shadow".into()], dir.clone(), OnConflict::Ask).unwrap()).await;
    assert_eq!(t.state, State::Done, "{t:?}");
    assert_eq!(run(&l, &h, &format!("grep -c root: {dir}/shadow; stat -c %U {dir}/shadow; rm -rf {dir}")).await, "1\ntester\n");

    // Remembered: the next time there is no question, and saving the host does not lose it.
    let users = || l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).unwrap().profiles[0].users.clone());
    assert_eq!(users(), [OtherUser { name: "root".into(), via: Via::Su, has_saved_password: true }]);
    let account = user_account(&h.id, &h.profiles[0].id, "root");
    assert_eq!(l.core.secrets.get(&account).unwrap().unwrap().as_str(), ROOT);
    l.core.save_host(h.clone(), Default::default()).unwrap();
    assert_eq!(users().len(), 1);
    l.purpose(&h, as_user("root", Via::Su), silent).connected().await;
    // A saved one that has become wrong is asked for again.
    l.core.secrets.set(&account, "changed since").unwrap();
    let s = l.purpose(&h, as_user("root", Via::Su), then_type(&[ROOT], false));
    s.connected().await;
    assert!(reason(&s.questions()[0]).1.contains("The saved password was not accepted"));
    // Forgotten when told to, and when the host goes.
    rpc::call(&l.core, "forget_user", json!({ "hostId": h.id, "profileId": h.profiles[0].id, "user": "root" })).await.unwrap();
    assert!(users().is_empty() && l.core.secrets.get(&account).unwrap().is_none());
    l.purpose(&h, as_user("locked", Via::Su), then_type(&["nobody-knows"], true)).connected().await;
    let account = user_account(&h.id, &h.profiles[0].id, "locked");
    assert!(l.core.secrets.get(&account).unwrap().is_some());
    l.core.delete_host(&h.id).unwrap();
    assert!(l.core.secrets.get(&account).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn files_as_another_user_with_sudo() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    let s = l.purpose(&h, as_user("root", Via::Sudo), then_type(&["not it", PASS], true));
    s.connected().await;
    assert!(matches!(&s.questions()[1], Question::Password { username, can_save: false, reason: Some(r), .. } if username == "tester" && r.contains("your own password")), "{:?}", s.questions());
    assert_eq!(l.core.session_files(&s.id).unwrap().list(None).await.unwrap().path, "/root");
    // Someone without a shell of their own, which su could not do. The login password is already saved.
    let h = with_password(&l, 2201, "tester");
    let account = password_account(&h.id, &h.profiles[0].id);
    l.core.save_host(h.clone(), [(h.profiles[0].id.clone(), secret(PASS))].into()).unwrap();
    assert!(l.core.secrets.get(&account).unwrap().is_some());
    let h = l.core.store.read(|db| db.hosts.iter().find(|x| x.id == h.id).cloned()).unwrap();
    let s = l.purpose(&h, as_user("www-data", Via::Sudo), trust);
    s.connected().await;
    assert_eq!(l.core.session_files(&s.id).unwrap().side.name, format!("{} as www-data", h.name));

    // A server whose sudo insists on a terminal gets one, and large files survive it.
    let p = with_password(&l, 2201, "picky");
    let s = l.purpose(&p, as_user("root", Via::Sudo), then_type(&["hard to please", "hard to please"], false));
    s.connected().await;
    let files = l.core.session_files(&s.id).unwrap();
    let big: Vec<u8> = (0..6_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as u8).collect();
    let mine = l.core.paths.home.join("big.bin");
    std::fs::write(&mine, &big).unwrap();
    let dir = scratch();
    files.make_folder("/tmp", dir.strip_prefix("/tmp/").unwrap()).await.unwrap();
    let t = transfer(&s, &files.upload(&[mine], dir.clone(), OnConflict::Ask).unwrap()).await;
    assert_eq!(t.state, State::Done, "{t:?}");
    let back = l.core.paths.home.join("back");
    let t = transfer(&s, &files.download(vec![format!("{dir}/big.bin")], &back).unwrap()).await;
    assert_eq!(t.state, State::Done, "{t:?}");
    assert!(std::fs::read(back.join("big.bin")).unwrap() == big);
    files.delete(&[dir]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/sshd"]
async fn another_user_who_is_not_let_in() {
    let l = lab();
    let h = l.host(l.profile(2201, Some("id_ed25519")));
    // Three times wrong is enough.
    let s = l.purpose(&h, as_user("root", Via::Su), then_type(&["a", "b", "c"], true));
    let e = s.failed().await;
    assert_eq!(e.code, Code::AuthFailed, "{e:?}");
    assert!(l.core.secrets.get(&user_account(&h.id, &h.profiles[0].id, "root")).unwrap().is_none());
    // No question helps when there is no such user, or no permission at all.
    let e = l.purpose(&h, as_user("nobody-here", Via::Su), trust).failed().await;
    assert!(e.message.contains("su did not open the files of nobody-here") && e.message.contains("does not exist"), "{e:?}");
    let locked = with_password(&l, 2201, "locked");
    let e = l.purpose(&locked, as_user("root", Via::Sudo), then_type(&["nobody-knows", "nobody-knows"], false)).failed().await;
    assert!(e.message.contains("not in the sudoers") && e.hint.as_ref().unwrap().contains("use su instead"), "{e:?}");
    // Saying no is not an error, and a name cannot carry a command.
    let e = l.purpose(&h, as_user("root", Via::Su), |q| if matches!(q, Question::HostKey { .. }) { Answer::Trust } else { Answer::Cancel }).failed().await;
    assert_eq!(e.code, Code::Cancelled);
    let marker = format!("/tmp/m-{}", new_id());
    let e = l.purpose(&h, as_user(&format!("root';touch${{IFS}}{marker};'"), Via::Su), trust).failed().await;
    assert!(e.message.contains("did not open"), "{e:?}");
    assert!(!run(&l, &h, &format!("ls {marker} 2>&1")).await.starts_with(&marker));
    let request = OpenRequest { host_id: h.id.clone(), purpose: as_user("-x", Via::Su), session_id: new_id(), cols: 80, rows: 24, ..Default::default() };
    assert!(l.core.open_session(request, s.rec.clone()).is_err());
    tokio::time::sleep(Duration::from_millis(50)).await;
}
