//! Real databases on a real server, opened through their own clients, from `e2e/databases`.
//! `cargo test -p patchbay-core --test databases -- --ignored`

mod common;

use std::sync::atomic::Ordering;

use common::*;
use patchbay_core::core::{Purpose, SecretOf};
use patchbay_core::model::*;
use patchbay_core::secrets::{database_account, secret_for_tests as secret, sudo_account};
use patchbay_core::session::Event;
use patchbay_core::session::prompt::{Answer, Question};
use patchbay_core::{Code, rpc};
use serde_json::json;

fn silent(q: &Question) -> Answer {
    match q {
        Question::HostKey { .. } => Answer::Trust,
        _ => panic!("asked {q:?}"),
    }
}

/// A server on which `tester` has the password for sudo saved.
fn server(l: &Lab) -> Host {
    let h = l.host(l.profile(2401, Some("id_ed25519")));
    let sudo = [(h.profiles[0].id.clone(), secret(PASS))].into();
    l.core.save_host_with(h, Default::default(), sudo).unwrap()
}

fn saved(l: &Lab, h: &Host, kind: DbKind, user: &str, password: Option<&str>) -> SavedDatabase {
    let d = SavedDatabase { host_id: h.id.clone(), kind, username: user.into(), database: if kind == DbKind::Redis { "" } else { "shop" }.into(), ..Default::default() };
    l.core.save_database(d, password.map(secret)).unwrap()
}

fn open(l: &Lab, h: &Host, d: &SavedDatabase, script: impl FnMut(&Question) -> Answer + Send + 'static) -> Live {
    l.purpose(h, Purpose::Database { id: d.id.clone() }, script)
}

fn keeps(l: &Lab, d: &SavedDatabase) -> bool {
    l.core.store.read(|db| db.databases.iter().any(|x| x.id == d.id && x.has_saved_password))
}

/// What to ask each one, and what only the right place answers. The password must not show.
async fn proves(s: &Live, ready: &str, ask: &str, answer: &str, hidden: &str) {
    s.sees(ready).await;
    s.type_in(&format!("{ask}\r")).await;
    s.sees(answer).await;
    let text = String::from_utf8_lossy(&s.rec.text.lock().unwrap()).into_owned();
    assert!(!text.contains(hidden), "the password is on the screen: {text}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases"]
async fn each_kind_opens_with_its_saved_password() {
    let l = lab();
    let h = server(&l);
    for (kind, user, password, ready, ask, answer) in [
        (DbKind::Mysql, "app", "my secret", "mysql>", "show tables;", "mysql_things"),
        (DbKind::Postgres, "app", "pg secret", "shop=>", "\\dt", "postgres_things"),
        (DbKind::Mongodb, "app", "mongo secret", "shop>", "show collections", "mongo_things"),
        (DbKind::Redis, "", "red is secret", "6379>", "ping", "PONG"),
    ] {
        let d = saved(&l, &h, kind, user, Some(password));
        proves(&open(&l, &h, &d, silent), ready, ask, answer, password).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases"]
async fn as_a_user_of_the_server_without_a_password_of_its_own() {
    let l = lab();
    let h = server(&l);
    for (kind, who, ready, ask, answer) in [(DbKind::Mysql, "root", "mysql>", "select user();", "root@localhost"), (DbKind::Postgres, "postgres", "shop=#", "select user;", "postgres")] {
        let d = SavedDatabase { host_id: h.id.clone(), kind, database: "shop".into(), sign_in: DbSignIn::System, run_as: who.into(), ..Default::default() };
        let d = l.core.save_database(d, None).unwrap();
        proves(&open(&l, &h, &d, silent), ready, ask, answer, PASS).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases"]
async fn a_typed_password_is_kept_once_it_works() {
    let l = lab();
    let h = server(&l);
    let d = saved(&l, &h, DbKind::Mysql, "app", None);
    // Wrong, and meant to be kept: it is not.
    let s = open(&l, &h, &d, then_type(&["wrong"], true));
    let e = s.failed().await;
    assert_eq!(e.code, Code::AuthFailed, "{e:?}");
    assert!(!keeps(&l, &d) && l.core.secrets.get(&database_account(&d.id)).unwrap().is_none());
    // Right, but not to be kept.
    let s = open(&l, &h, &d, then_type(&["my secret"], false));
    proves(&s, "mysql>", "show tables;", "mysql_things", "my secret").await;
    s.type_in("exit\r").await;
    assert_eq!(s.closed().await, (Some(0), false));
    assert!(!keeps(&l, &d));
    let s = open(&l, &h, &d, then_type(&["my secret"], true));
    s.sees("mysql>").await;
    s.until("the password to be kept", |_, _| keeps(&l, &d).then_some(())).await;
    // From now on nothing is asked.
    proves(&open(&l, &h, &d, silent), "mysql>", "show tables;", "mysql_things", "my secret").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases"]
async fn a_saved_password_that_went_stale_is_asked_for_again() {
    let l = lab();
    let h = server(&l);
    for (kind, user, right, ready) in [(DbKind::Postgres, "app", "pg secret", "shop=>"), (DbKind::Mongodb, "app", "mongo secret", "shop>")] {
        let d = saved(&l, &h, kind, user, Some("from last year"));
        assert_eq!(open(&l, &h, &d, silent).failed().await.code, Code::AuthFailed);
        let s = open(&l, &h, &d, then_type(&[right], true));
        s.sees(ready).await;
        assert!(matches!(&s.questions()[..], [Question::Password { reason: Some(r), .. }] if r.contains("not accepted")), "{:?}", s.questions());
        s.until("the new password", |_, _| l.core.secrets.get(&database_account(&d.id)).unwrap().is_some_and(|p| p.as_str() == right).then_some(())).await;
    }
    // Redis turns the password down and stays.
    let d = saved(&l, &h, DbKind::Redis, "", Some("from last year"));
    let s = open(&l, &h, &d, silent);
    s.until("a notice", |e, _| e.iter().any(|e| matches!(e, Event::Notice { message } if message.contains("did not accept"))).then_some(())).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases"]
async fn in_a_container_and_with_what_is_missing() {
    let l = lab();
    let h = server(&l);
    let within = |container: &str, kind, sign_in, run_as: &str| {
        let d = SavedDatabase { host_id: h.id.clone(), kind, container: container.into(), username: "app".into(), database: "shop".into(), sign_in, run_as: run_as.into(), ..Default::default() };
        l.core.save_database(d, (sign_in == DbSignIn::Password).then(|| secret("my secret"))).unwrap()
    };
    let s = open(&l, &h, &within("store", DbKind::Mysql, DbSignIn::Password, ""), silent);
    s.sees("in the container as its own user").await;
    proves(&s, "mysql>", "show tables;", "mysql_things", "my secret").await;
    let s = open(&l, &h, &within("store", DbKind::Postgres, DbSignIn::System, "postgres"), silent);
    s.sees("in the container as postgres").await;
    let s = open(&l, &h, &within("nowhere", DbKind::Mysql, DbSignIn::None, ""), silent);
    s.sees("No such container: nowhere").await;
    s.closed().await;
    // The other test server has no clients at all.
    let bare = l.host(l.profile(2201, Some("id_ed25519")));
    let e = open(&l, &bare, &saved(&l, &bare, DbKind::Mongodb, "app", Some("x")), silent).failed().await;
    assert_eq!(e.code, Code::NotFound);
    assert!(e.message.contains("mongosh is not installed on box"), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs e2e/databases with --profile cassandra"]
async fn cassandra_too() {
    let l = lab();
    let h = server(&l);
    let d = SavedDatabase { host_id: h.id.clone(), kind: DbKind::Cassandra, host: "ring".into(), username: "cassandra".into(), ..Default::default() };
    let d = l.core.save_database(d, Some(secret("cassandra"))).unwrap();
    proves(&open(&l, &h, &d, silent), "cqlsh>", "describe keyspaces;", "system_auth", "Password: cassandra").await;
    let d = l.core.save_database(d, Some(secret("wrong"))).unwrap();
    assert_eq!(open(&l, &h, &d, silent).failed().await.code, Code::AuthFailed);
}

/// Needs no server.
#[tokio::test]
async fn passwords_are_shown_only_to_the_owner_and_go_when_their_place_goes() {
    let l = lab();
    let h = server(&l);
    let d = saved(&l, &h, DbKind::Mysql, "app", Some("my secret"));
    let p = h.profiles[0].id.clone();
    let ask = |what: serde_json::Value| rpc::call(&l.core, "show_password", what);
    let (db, sudo) = (json!({ "of": "database", "id": d.id }), json!({ "of": "sudo", "hostId": h.id, "profileId": p }));
    // Somebody else at the keyboard.
    assert_eq!(ask(db.clone()).await.unwrap_err().code, Code::NotAllowed);
    l.os.yes.store(true, Ordering::Relaxed);
    assert_eq!(ask(db.clone()).await.unwrap(), json!("my secret"));
    assert_eq!(ask(sudo).await.unwrap(), json!(PASS));
    assert_eq!(l.core.reveal(&SecretOf::Login { host_id: h.id.clone(), profile_id: p.clone() }).await.unwrap_err().code, Code::NotFound);
    // Asked each time, with what for.
    let asked = l.os.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 4);
    assert!(asked[1].contains("show the password of shop on box"), "{asked:?}");
    // No state that the interface gets has them.
    let all = rpc::call(&l.core, "snapshot", json!({})).await.unwrap().to_string();
    assert!(all.contains("\"hasSavedSudo\":true") && !all.contains("my secret") && !all.contains(PASS));
    let file = std::fs::read_to_string(l.core.paths.data_dir.join("patchbay.json")).unwrap();
    assert!(!file.contains("my secret") && !file.contains(PASS));
    // Without a password sign-in there is nothing to keep.
    let d = l.core.save_database(SavedDatabase { sign_in: DbSignIn::None, ..d }, None).unwrap();
    assert!(!d.has_saved_password && l.core.secrets.get(&database_account(&d.id)).unwrap().is_none());
    let d = l.core.save_database(SavedDatabase { sign_in: DbSignIn::Password, ..d }, Some(secret("again"))).unwrap();
    l.core.delete_host(&h.id).unwrap();
    assert!(l.core.secrets.get(&database_account(&d.id)).unwrap().is_none() && l.core.secrets.get(&sudo_account(&h.id, &p)).unwrap().is_none());
    assert!(l.core.store.read(|db| db.databases.is_empty()));
}
