//! Importing `~/.ssh/config` into saved hosts, and noticing later edits.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use patchbay_core::agent::Agent;
use patchbay_core::core::Later;
use patchbay_core::import::EntryState;
use patchbay_core::model::*;
use patchbay_core::secrets::MemoryStore;
use patchbay_core::{Core, Paths, Platform, Result};

struct Quiet;
impl Platform for Quiet {
    fn pick_key_file(&self, _: &Path) -> Later<Option<PathBuf>> { Box::pin(async { None }) }
    fn save_file(&self, _: &str, _: &str) -> Later<Option<PathBuf>> { Box::pin(async { None }) }
    fn copy_text(&self, _: &str) -> Result<()> { Ok(()) }
    fn read_text(&self) -> Result<String> { Ok(String::new()) }
    fn share_text(&self, _: &str, _: (f64, f64)) -> Result<()> { Ok(()) }
    fn can_share(&self) -> bool { false }
    fn reveal(&self, _: &Path) -> Result<()> { Ok(()) }
    fn open_url(&self, _: &str) -> Result<()> { Ok(()) }
    fn changed(&self) {}
}

fn core(dir: &Path) -> Arc<Core> {
    let paths = Paths { home: dir.into(), ssh_dir: dir.join(".ssh"), data_dir: dir.join("data"), downloads: dir.join("Downloads"), system_known_hosts: vec![] };
    Core::new(paths, Arc::new(MemoryStore::default()), Agent::default(), Arc::new(Quiet)).unwrap()
}

const CONFIG: &str = "
Host dgx
  HostName 10.0.0.9
  User researcher
  Port 2222
  IdentityFile ~/.ssh/lab_dgx
  ProxyJump gate,ops@hop.example:2200
Host gate
  HostName gate.example
Host lost
  IdentityFile ~/keys/not_here
Host typed
  PubkeyAuthentication no
Host *
  User me
";

#[test]
fn import_update_ignore() {
    let d = tempfile::tempdir().unwrap();
    let ssh = d.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    let made = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(ssh.join("lab_dgx")).status().unwrap();
    assert!(made.success());
    std::fs::write(ssh.join("config"), CONFIG).unwrap();
    let c = core(d.path());
    assert_eq!(c.first_import().unwrap(), 4);
    assert_eq!(c.first_import().unwrap(), 0, "only once");

    let hosts = c.store.read(|db| db.hosts.clone());
    let get = |n: &str| hosts.iter().find(|h| h.name == n).unwrap();
    let dgx = &get("dgx").profiles[0];
    assert_eq!((dgx.hostname.as_str(), dgx.port, dgx.username.as_str(), dgx.auth), ("10.0.0.9", 2222, "researcher", AuthMethod::Key));
    let key = c.store.read(|db| db.keys.iter().find(|k| k.name == "lab_dgx").unwrap().id.clone());
    assert_eq!(dgx.key_id.as_ref(), Some(&key));
    assert_eq!(dgx.jumps[0], Jump::Host { host_id: get("gate").id.clone(), profile_id: None });
    assert_eq!(dgx.jumps[1], Jump::Address { hostname: "hop.example".into(), port: 2200, username: Some("ops".into()) });
    assert_eq!(get("typed").profiles[0].auth, AuthMethod::Password);
    assert_eq!(get("gate").profiles[0].auth, AuthMethod::Agent);
    // The missing key file is kept as a link, and shows up as missing.
    let lost = get("lost").profiles[0].key_id.clone().unwrap();
    let r = c.key(&lost).unwrap();
    assert!(!patchbay_core::keys::view(&r, &Default::default()).has_private);

    // The user renames it and adds a profile. Then the file changes.
    let mut h = get("dgx").clone();
    h.name = "DGX H100".into();
    h.tags = vec!["gpu".into()];
    let mut second = h.profiles[0].clone();
    second.id = String::new();
    second.name = "Direct".into();
    second.jumps.clear();
    h.profiles.push(second);
    c.save_host(h, Default::default()).unwrap();
    std::fs::write(ssh.join("config"), CONFIG.replace("Port 2222", "Port 2022")).unwrap();
    let state = |c: &Core, a: &str| c.config_status().items.into_iter().find(|i| i.entry.alias == a).unwrap().state;
    assert_eq!(state(&c, "dgx"), EntryState::Changed);
    assert_eq!(state(&c, "gate"), EntryState::Imported);
    c.import_config(&["dgx".into()]).unwrap();
    let h = c.store.read(|db| db.hosts.iter().find(|h| h.name == "DGX H100").cloned()).unwrap();
    assert_eq!((h.profiles[0].port, h.profiles[1].port, h.profiles.len(), h.tags.len()), (2022, 2222, 2, 1));
    assert_eq!(state(&c, "dgx"), EntryState::Imported);

    // A deleted host does not come back by itself, but can be asked for.
    let id = c.store.read(|db| db.hosts.iter().find(|h| h.name == "typed").unwrap().id.clone());
    c.delete_host(&id).unwrap();
    assert_eq!(state(&c, "typed"), EntryState::Ignored);
    c.import_config(&["typed".into()]).unwrap();
    assert_eq!(state(&c, "typed"), EntryState::Imported);
    // The config file itself was never written.
    assert_eq!(std::fs::read_to_string(ssh.join("config")).unwrap(), CONFIG.replace("Port 2222", "Port 2022"));
}

#[test]
fn moving_between_workspaces_and_copies() {
    let d = tempfile::tempdir().unwrap();
    let c = core(d.path());
    let h: Host = serde_json::from_value(serde_json::json!({
        "name": "a", "profiles": [{ "id": "p1", "name": "Direct", "hostname": "h", "port": 22, "username": "u", "auth": "password" }]
    }))
    .unwrap();
    let pw = [("p1".to_string(), patchbay_core::secrets::secret_for_tests("s3cret"))].into();
    let h = c.save_host(h, pw).unwrap();
    assert!(h.profiles[0].has_saved_password);
    let copy = c.duplicate_host(&h.id).unwrap();
    assert_eq!(copy.name, "a copy");
    assert!(!copy.profiles[0].has_saved_password && copy.profiles[0].id != h.profiles[0].id);
    assert_eq!(c.duplicate_host(&h.id).unwrap().name, "a copy 2");
    assert!(c.edit_host(&h.id, |h| { h.workspace_id = Some("nope".into()); Ok(()) }).is_err());
}
