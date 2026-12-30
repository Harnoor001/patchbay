//! The application: saved state plus live sessions.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::agent::Agent;
use crate::error::{AppError, Code, Result};
use crate::external;
use crate::keys::{self, KeyView};
use crate::known_hosts::KnownHosts;
use crate::model::*;
use crate::secrets::{Secret, SecretStore, passphrase_account, password_account};
use crate::session::auth::{AuthContext, SavedFlags};
use crate::session::connect::{self, Hop};
use crate::session::prompt::{Prompts, Ui};
use crate::session::shell::{self, Backlog, Controls, End, Input};
use crate::session::{ConnectionInfo, Event, Sink, Stage};
use crate::store::Store;
use crate::validate;

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub ssh_dir: PathBuf,
    pub data_dir: PathBuf,
    pub system_known_hosts: Vec<PathBuf>,
}

impl Paths {
    pub fn standard(data_dir: PathBuf) -> Result<Self> {
        let home = dirs::home_dir().ok_or_else(|| AppError::new(Code::Io, "Your home folder could not be found."))?;
        Ok(Self {
            ssh_dir: home.join(".ssh"),
            home,
            data_dir,
            system_known_hosts: vec!["/etc/ssh/ssh_known_hosts".into()],
        })
    }
}

pub type Later<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// What the operating system provides. File choices are made here, on the trusted side, so the
/// UI can never name an arbitrary path.
pub trait Platform: Send + Sync {
    fn pick_key_file(&self, start_in: &Path) -> Later<Option<PathBuf>>;
    fn save_file(&self, suggested: &str) -> Later<Option<PathBuf>>;
    fn copy_text(&self, text: &str) -> Result<()>;
    fn read_text(&self) -> Result<String>;
    /// Opens the share sheet. `at` is where the button is, in window coordinates.
    fn share_text(&self, text: &str, at: (f64, f64)) -> Result<()>;
    fn can_share(&self) -> bool;
    fn reveal(&self, path: &Path) -> Result<()>;
    fn open_url(&self, url: &str) -> Result<()>;
    /// Other terminal apps on this computer that can open a connection.
    fn terminals(&self) -> Vec<TerminalApp> {
        vec![]
    }
    /// Opens a launch file in one of them.
    fn open_in_terminal(&self, _app: &str, _launch: &Path) -> Result<()> {
        Err(AppError::not_found("terminal app"))
    }
    /// Tells the UI that saved state changed.
    fn changed(&self);
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalApp {
    pub id: String,
    pub name: String,
}

pub struct Core {
    pub paths: Paths,
    pub store: Store,
    pub secrets: Arc<dyn SecretStore>,
    pub known: KnownHosts,
    pub agent: Agent,
    pub platform: Arc<dyn Platform>,
    pub prompts: Arc<Prompts>,
    sessions: Mutex<HashMap<String, Arc<Controls>>>,
    pub(crate) imports: Mutex<HashMap<String, PathBuf>>,
}

/// Everything the UI needs to draw itself.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub hosts: Vec<Host>,
    pub keys: Vec<KeyView>,
    pub workspaces: Vec<Workspace>,
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    pub agent_running: bool,
    pub can_share: bool,
    pub terminals: Vec<TerminalApp>,
    pub ssh_dir: String,
    pub local_user: String,
    pub computer_name: String,
    pub notice: Option<String>,
    pub version: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub session_id: String,
    pub host_id: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    /// Use this key just for now, whatever the profile says.
    #[serde(default)]
    pub key_id: Option<String>,
    pub cols: u32,
    pub rows: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestRequest {
    pub session_id: String,
    pub profile: Profile,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub password: Option<Secret>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub host_id: String,
    pub reachable: bool,
    pub millis: Option<u64>,
    pub message: Option<String>,
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

struct Flags(std::sync::Weak<Core>);

impl SavedFlags for Flags {
    fn password_saved(&self, host_id: &str, profile_id: &str) {
        let Some(core) = self.0.upgrade() else { return };
        let _ = core.store.write(|db| {
            let p = db.hosts.iter_mut().find(|h| h.id == host_id).and_then(|h| h.profiles.iter_mut().find(|p| p.id == profile_id));
            if let Some(p) = p {
                p.has_saved_password = true;
            }
            Ok(())
        });
        core.platform.changed();
    }

    fn passphrase_saved(&self, key_id: &str) {
        let Some(core) = self.0.upgrade() else { return };
        let _ = core.store.write(|db| {
            if let Some(k) = db.keys.iter_mut().find(|k| k.id == key_id) {
                k.has_saved_passphrase = true;
            }
            Ok(())
        });
        core.platform.changed();
    }
}

impl Core {
    pub fn new(paths: Paths, secrets: Arc<dyn SecretStore>, agent: Agent, platform: Arc<dyn Platform>) -> Result<Arc<Self>> {
        let store = Store::open(&paths.data_dir)?;
        let known = KnownHosts {
            user_file: paths.ssh_dir.join("known_hosts"),
            system_files: paths.system_known_hosts.clone(),
        };
        let core = Arc::new(Self {
            paths,
            store,
            secrets,
            known,
            agent,
            platform,
            prompts: Arc::default(),
            sessions: Mutex::default(),
            imports: Mutex::default(),
        });
        // A crash or power cut leaves entries that never ended. Close them.
        core.store.write(|db| {
            for h in db.history.iter_mut().filter(|h| h.ok && h.ended_at.is_none()) {
                h.ended_at = Some(h.started_at);
            }
            Ok(())
        })?;
        Ok(core)
    }

    // ---- state ------------------------------------------------------------------------------

    /// Looks for keys again and returns the current state.
    pub async fn snapshot(&self) -> Result<Snapshot> {
        self.rescan_keys()?;
        let agent = self.agent.fingerprints().await;
        let agent_running = self.agent.connect().await.is_ok();
        Ok(self.store.read(|db| Snapshot {
            hosts: db.hosts.clone(),
            keys: db.keys.iter().map(|k| keys::view(k, &agent)).collect(),
            workspaces: db.workspaces.clone(),
            settings: db.settings.clone(),
            history: db.history.clone(),
            agent_running,
            can_share: self.platform.can_share(),
            terminals: self.platform.terminals(),
            ssh_dir: self.paths.ssh_dir.display().to_string(),
            local_user: whoami::username(),
            computer_name: whoami::fallible::hostname().unwrap_or_else(|_| "this-computer".into()),
            notice: self.store.notice(),
            version: env!("CARGO_PKG_VERSION"),
        }))
    }

    pub fn rescan_keys(&self) -> Result<()> {
        let config_keys: Vec<PathBuf> = self.config_entries().0.into_iter().flat_map(|e| e.identity_files).collect();
        let before = self.store.read(|db| db.keys.clone());
        let mut next = before.clone();
        let extra: Vec<PathBuf> = before
            .iter()
            .flat_map(|k| [&k.private_path, &k.public_path])
            .flatten()
            .map(PathBuf::from)
            .chain(config_keys)
            .filter(|p| p.is_file())
            .collect();
        if keys::reconcile(&mut next, &self.paths.ssh_dir, &extra) {
            self.store.write(|db| {
                // Apply to the current list, which may have moved on since it was read.
                keys::reconcile(&mut db.keys, &self.paths.ssh_dir, &extra);
                Ok(())
            })?;
        }
        Ok(())
    }

    // ---- hosts ------------------------------------------------------------------------------

    /// Creates or updates a host. `passwords` maps a profile id to a password to save, or to an
    /// empty string to forget the saved one.
    pub fn save_host(&self, mut draft: Host, passwords: HashMap<String, Secret>) -> Result<Host> {
        validate::host(&mut draft)?;
        let mut seen = HashSet::new();
        for p in &mut draft.profiles {
            if !id_ok(&p.id) || !seen.insert(p.id.clone()) {
                p.id = new_id();
                seen.insert(p.id.clone());
            }
        }
        if !draft.profiles.iter().any(|p| p.id == draft.default_profile_id) {
            draft.default_profile_id = draft.profiles[0].id.clone();
        }
        let old = self.store.read(|db| db.hosts.iter().find(|h| h.id == draft.id).cloned());
        let now = now_ms();
        draft.updated_at = now;
        match &old {
            Some(o) => {
                // Facts the form does not own.
                draft.created_at = o.created_at;
                draft.last_connected_at = o.last_connected_at;
                draft.last_result = o.last_result.clone();
                draft.config_origin = o.config_origin.clone();
            }
            None => {
                draft.id = new_id();
                draft.created_at = now;
                draft.last_connected_at = None;
                draft.last_result = None;
            }
        }
        self.check_references(&draft)?;
        for p in &mut draft.profiles {
            p.has_saved_password =
                old.as_ref().and_then(|o| o.profiles.iter().find(|x| x.id == p.id)).is_some_and(|x| x.has_saved_password);
            let account = password_account(&draft.id, &p.id);
            match passwords.get(&p.id) {
                Some(s) if s.is_empty() => {
                    self.secrets.delete(&account)?;
                    p.has_saved_password = false;
                }
                Some(s) => {
                    self.secrets.set(&account, s)?;
                    p.has_saved_password = true;
                }
                None => {}
            }
        }
        // Passwords of profiles that were removed should not linger.
        for gone in old.iter().flat_map(|o| &o.profiles).filter(|p| p.has_saved_password && !seen.contains(&p.id)) {
            let _ = self.secrets.delete(&password_account(&draft.id, &gone.id));
        }
        self.store.write(|db| {
            match db.hosts.iter_mut().find(|h| h.id == draft.id) {
                Some(h) => *h = draft.clone(),
                None => db.hosts.push(draft.clone()),
            }
            Ok(())
        })?;
        Ok(draft)
    }

    fn check_references(&self, h: &Host) -> Result<()> {
        self.store.read(|db| {
            if h.workspace_id.as_ref().is_some_and(|w| !db.workspaces.iter().any(|x| x.id == *w)) {
                return Err(AppError::not_found("workspace"));
            }
            for p in &h.profiles {
                if p.key_id.as_ref().is_some_and(|k| !db.keys.iter().any(|x| x.id == *k)) {
                    return Err(AppError::not_found("key"));
                }
                if p.auth == AuthMethod::Key && p.key_id.is_none() {
                    return Err(AppError::invalid(format!("Choose a key for \u{201c}{}\u{201d}, or another way to sign in.", p.name)));
                }
                // Follow every jump, using this version of the host, to refuse loops.
                let mut trail = vec![];
                jump_trail(db, h, p, &mut trail)?;
            }
            Ok(())
        })
    }

    pub fn delete_host(&self, id: &str) -> Result<()> {
        let removed = self.store.write(|db| {
            let i = db.hosts.iter().position(|h| h.id == id).ok_or_else(|| AppError::not_found("host"))?;
            let users: Vec<&str> = db
                .hosts
                .iter()
                .filter(|h| h.id != id && h.profiles.iter().flat_map(|p| &p.jumps).any(|j| matches!(j, Jump::Host { host_id, .. } if host_id == id)))
                .map(|h| h.name.as_str())
                .collect();
            if !users.is_empty() {
                return Err(AppError::invalid(format!("Other hosts connect through this one: {}.", users.join(", ")))
                    .hint("Change their jump host first."));
            }
            db.history.retain(|e| e.host_id != id);
            let host = db.hosts.remove(i);
            if let Some(o) = &host.config_origin {
                // Otherwise the next look at the config file would bring it straight back.
                db.ignored_aliases.push(o.alias.clone());
            }
            Ok(host)
        })?;
        for p in removed.profiles.iter().filter(|p| p.has_saved_password) {
            let _ = self.secrets.delete(&password_account(&removed.id, &p.id));
        }
        Ok(())
    }

    pub fn duplicate_host(&self, id: &str) -> Result<Host> {
        self.store.write(|db| {
            let mut h = db.hosts.iter().find(|h| h.id == id).cloned().ok_or_else(|| AppError::not_found("host"))?;
            let default = h.profiles.iter().position(|p| p.id == h.default_profile_id).unwrap_or(0);
            h.id = new_id();
            let base = h.name.chars().take(70).collect::<String>();
            h.name = (1..)
                .map(|n| if n == 1 { format!("{base} copy") } else { format!("{base} copy {n}") })
                .find(|n| !db.hosts.iter().any(|x| x.name == *n))
                .expect("names do not run out");
            for p in &mut h.profiles {
                p.id = new_id();
                // Passwords are not copied. Each saved password belongs to one profile.
                p.has_saved_password = false;
            }
            h.default_profile_id = h.profiles[default].id.clone();
            (h.pinned, h.config_origin, h.last_connected_at, h.last_result) = (false, None, None, None);
            (h.created_at, h.updated_at) = (now_ms(), now_ms());
            let at = db.hosts.iter().position(|x| x.id == id).map_or(db.hosts.len(), |i| i + 1);
            db.hosts.insert(at, h.clone());
            Ok(h)
        })
    }

    /// Small changes made directly from a list: pin, move, choose a key or profile.
    pub fn edit_host(&self, id: &str, f: impl FnOnce(&mut Host) -> Result<()>) -> Result<Host> {
        let mut h = self.store.read(|db| db.hosts.iter().find(|h| h.id == id).cloned()).ok_or_else(|| AppError::not_found("host"))?;
        f(&mut h)?;
        self.check_references(&h)?;
        self.store.write(|db| {
            let slot = db.hosts.iter_mut().find(|x| x.id == id).ok_or_else(|| AppError::not_found("host"))?;
            *slot = h.clone();
            Ok(())
        })?;
        Ok(h)
    }

    pub async fn probe(&self, ids: Vec<String>) -> Vec<Probe> {
        let targets: Vec<Host> = self.store.read(|db| db.hosts.iter().filter(|h| ids.contains(&h.id)).cloned().collect());
        futures::future::join_all(targets.into_iter().map(|h| async move {
            let Some(p) = h.profile(None).cloned() else {
                return Probe { host_id: h.id, reachable: false, millis: None, message: None };
            };
            if !p.jumps.is_empty() {
                let message = Some("Only reachable through a jump host, so it was not checked.".into());
                return Probe { host_id: h.id, reachable: false, millis: None, message };
            }
            let mut start = Instant::now();
            let result = connect::open_tcp(&p.hostname, p.port, Duration::from_secs(5), |s| {
                if s == Stage::Connecting {
                    start = Instant::now();
                }
            })
            .await;
            let millis = start.elapsed().as_millis() as u64;
            match result {
                Ok(_) => Probe { host_id: h.id, reachable: true, millis: Some(millis), message: None },
                Err(e) => Probe { host_id: h.id, reachable: false, millis: None, message: Some(e.message) },
            }
        }))
        .await
    }

    // ---- keys -------------------------------------------------------------------------------

    pub fn key(&self, id: &str) -> Result<KeyRecord> {
        self.store.read(|db| db.keys.iter().find(|k| k.id == id).cloned()).ok_or_else(|| AppError::not_found("key"))
    }

    pub fn edit_key(&self, id: &str, f: impl FnOnce(&mut KeyRecord) -> Result<()>) -> Result<()> {
        self.store.write(|db| f(db.keys.iter_mut().find(|k| k.id == id).ok_or_else(|| AppError::not_found("key"))?))
    }

    /// Takes a key out of Patchbay. Its files are not touched, and it can be brought back.
    pub fn remove_key(&self, id: &str) -> Result<()> {
        self.store.write(|db| {
            let users: Vec<&str> = db
                .hosts
                .iter()
                .filter(|h| h.profiles.iter().any(|p| p.auth == AuthMethod::Key && p.key_id.as_deref() == Some(id)))
                .map(|h| h.name.as_str())
                .collect();
            if !users.is_empty() {
                return Err(AppError::invalid(format!("This key is still used by {}.", users.join(", ")))
                    .hint("Choose another key for those hosts first."));
            }
            let k = db.keys.iter_mut().find(|k| k.id == id).ok_or_else(|| AppError::not_found("key"))?;
            k.hidden = true;
            Ok(())
        })
    }

    pub fn forget_passphrase(&self, id: &str) -> Result<()> {
        self.secrets.delete(&passphrase_account(id))?;
        self.edit_key(id, |k| {
            k.has_saved_passphrase = false;
            Ok(())
        })
    }

    /// Unlocks a key file for something other than connecting, such as adding it to the agent.
    pub async fn unlock_key(&self, k: &KeyRecord, passphrase: Option<Secret>) -> Result<russh::keys::PrivateKey> {
        let path = k.private_path.clone().ok_or_else(|| AppError::new(Code::KeyMissing, "The private half of this key is not on this computer."))?;
        let pass = match passphrase.filter(|p| !p.is_empty()) {
            Some(p) => Some(p),
            None if k.has_saved_passphrase => self.secrets.get(&passphrase_account(&k.id))?,
            None => None,
        };
        tokio::task::spawn_blocking(move || keys::load_private(Path::new(&path), pass.as_deref().map(String::as_str)))
            .await
            .map_err(|_| AppError::new(Code::Internal, "Could not read the key."))?
            .map_err(unlock_error)
    }

    pub async fn generate_key(&self, spec: keys::GenerateSpec) -> Result<String> {
        let name = validate::label(&spec.name, "key", 80)?;
        let ssh_dir = self.paths.ssh_dir.clone();
        let (spec, made) = tokio::task::spawn_blocking(move || {
            let r = keys::generate(&spec, &ssh_dir);
            (spec, r)
        })
        .await
        .map_err(|_| AppError::new(Code::Internal, "Could not create the key."))?;
        let (private, public, key) = made?;
        let id = new_id();
        let mut record = KeyRecord {
            id: id.clone(),
            name,
            description: spec.description.trim().to_string(),
            private_path: Some(private.display().to_string()),
            public_path: Some(public.display().to_string()),
            fingerprint: Some(keys::fingerprint(&key)),
            origin: KeyOrigin::Generated,
            added_at: now_ms(),
            ..Default::default()
        };
        if let Some(p) = spec.passphrase.as_ref().filter(|p| spec.save_passphrase && !p.is_empty()) {
            // The key is already made. Failing to save its passphrase must not hide that.
            record.has_saved_passphrase = self.secrets.set(&passphrase_account(&id), p).is_ok();
        }
        self.store.write(|db| {
            record.cord = keys::next_cord(&db.keys);
            // A rescan may have found the new files in the meantime.
            db.keys.retain(|k| k.private_path != record.private_path);
            db.keys.push(record);
            Ok(())
        })?;
        Ok(id)
    }

    // ---- sessions ---------------------------------------------------------------------------

    fn auth_context(self: &Arc<Self>) -> AuthContext {
        AuthContext { agent: self.agent.clone(), secrets: self.secrets.clone(), flags: Arc::new(Flags(Arc::downgrade(self))) }
    }

    /// Works out every machine on the way to a profile, target last.
    fn route(&self, host: &Host, profile: &Profile, password: Option<Secret>) -> Result<Vec<Hop>> {
        self.store.read(|db| {
            let mut hops = vec![];
            let mut trail = vec![];
            add_hops(db, host, profile, &mut trail, &mut hops)?;
            if let Some(target) = hops.last_mut() {
                target.given_password = password.filter(|p| !p.is_empty());
            }
            Ok(hops)
        })
    }

    fn register(&self, id: &str, cols: u32, rows: u32) -> Result<(Arc<Controls>, mpsc::Receiver<Input>)> {
        if !id_ok(id) {
            return Err(AppError::invalid("That session id is not valid."));
        }
        let (tx, rx) = mpsc::channel(256);
        let controls = Arc::new(Controls {
            input: tx,
            size: Mutex::new((cols.clamp(2, 1000), rows.clamp(1, 1000))),
            backlog: Backlog::default(),
            cancel: CancellationToken::new(),
        });
        let mut s = self.sessions.lock().unwrap();
        if s.contains_key(id) {
            return Err(AppError::invalid("That session is already open."));
        }
        s.insert(id.to_string(), controls.clone());
        Ok((controls, rx))
    }

    /// The host and profile to use, with a different key swapped in if one was asked for.
    fn choose(&self, host_id: &str, profile_id: Option<&str>, key_id: Option<String>) -> Result<(Host, Profile)> {
        let host = self.store.read(|db| db.hosts.iter().find(|h| h.id == host_id).cloned()).ok_or_else(|| AppError::not_found("host"))?;
        let mut profile = host.profile(profile_id).cloned().ok_or_else(|| AppError::not_found("profile"))?;
        if let Some(k) = key_id {
            self.key(&k)?;
            profile.auth = AuthMethod::Key;
            profile.key_id = Some(k);
        }
        Ok((host, profile))
    }

    /// Opens the connection in another terminal app. Returns that app's name.
    pub fn open_external(&self, app: &str, host_id: &str, profile_id: Option<&str>, key_id: Option<String>) -> Result<String> {
        let app = self.platform.terminals().into_iter().find(|t| t.id == app).ok_or_else(|| {
            AppError::new(Code::NotFound, "That terminal app is not installed.").hint("Choose another one in Settings.")
        })?;
        let (host, profile) = self.choose(host_id, profile_id, key_id)?;
        let hops = self.route(&host, &profile, None)?;
        let config = external::config(&hops, &profile.advanced.env, &profile.advanced.startup_command, &self.known.user_file)?;
        let launch = external::prepare(&self.paths.data_dir.join("external"), &config)?;
        self.platform.open_in_terminal(&app.id, &launch)?;
        let now = now_ms();
        self.store.write(|db| {
            push_history(db, HistoryEntry {
                id: new_id(),
                host_id: host.id,
                key_id: profile.key_id.filter(|_| profile.auth == AuthMethod::Key),
                profile_id: profile.id,
                started_at: now,
                ended_at: Some(now),
                ok: true,
                message: None,
                opened_in: Some(app.name.clone()),
            });
            Ok(())
        })?;
        self.platform.changed();
        Ok(app.name)
    }

    /// Starts connecting and returns at once. Everything after that is reported to `sink`.
    pub fn open_session(self: &Arc<Self>, req: OpenRequest, sink: Arc<dyn Sink>) -> Result<()> {
        let (host, profile) = self.choose(&req.host_id, req.profile_id.as_deref(), req.key_id)?;
        let hops = self.route(&host, &profile, None)?;
        let (controls, input) = self.register(&req.session_id, req.cols, req.rows)?;
        let core = self.clone();
        tokio::spawn(async move {
            let entry = HistoryEntry {
                id: new_id(),
                host_id: host.id.clone(),
                profile_id: profile.id.clone(),
                key_id: profile.key_id.clone().filter(|_| profile.auth == AuthMethod::Key),
                started_at: now_ms(),
                ended_at: None,
                ok: false,
                message: None,
                opened_in: None,
            };
            core.run_session(&hops, &profile, controls, input, sink, entry).await;
            core.sessions.lock().unwrap().remove(&req.session_id);
        });
        Ok(())
    }

    async fn run_session(
        self: &Arc<Self>,
        hops: &[Hop],
        profile: &Profile,
        controls: Arc<Controls>,
        input: mpsc::Receiver<Input>,
        sink: Arc<dyn Sink>,
        entry: HistoryEntry,
    ) {
        let ui = Ui::new(sink.clone(), self.prompts.clone(), controls.cancel.clone());
        let conn = match connect::connect(hops, &self.known, &ui, &self.auth_context()).await {
            Ok(c) => c,
            Err(error) => {
                self.record_failure(entry, &error);
                sink.event(Event::Failed { error, was_connected: false });
                return;
            }
        };
        let label = hops.last().map(|h| h.label.clone()).unwrap_or_default();
        sink.event(Event::Stage { stage: Stage::OpeningShell, hop: hops.len(), hops: hops.len(), label });
        let info = conn.info.clone();
        let started = std::sync::atomic::AtomicBool::new(false);
        let result = shell::run(&conn, &profile.advanced, &controls, input, &sink, || {
            started.store(true, Ordering::Relaxed);
            self.record_start(&entry);
            sink.event(Event::Connected { info });
        })
        .await;
        conn.close().await;
        match result {
            Ok(End::Exited(exit_status)) => {
                self.record_end(&entry.id, None);
                sink.event(Event::Closed { exit_status, by_user: false });
            }
            Ok(End::ByUser) => {
                self.record_end(&entry.id, None);
                sink.event(Event::Closed { exit_status: None, by_user: true });
            }
            Ok(End::Lost(why)) => {
                self.record_end(&entry.id, Some(why.clone()));
                let error = AppError::new(Code::ConnectionLost, why).hint("Reconnect when the network is back.");
                sink.event(Event::Failed { error, was_connected: true });
            }
            Err(error) => {
                self.record_failure(entry, &error);
                sink.event(Event::Failed { error, was_connected: false });
            }
        }
    }

    /// Goes through the whole sign-in, then hangs up. Nothing is saved except a trusted host key.
    pub async fn test_connection(self: &Arc<Self>, req: TestRequest, sink: Arc<dyn Sink>) -> Result<ConnectionInfo> {
        let mut profile = req.profile;
        validate::profile(&mut profile)?;
        let saved = req.host_id.as_ref().and_then(|id| self.store.read(|db| db.hosts.iter().find(|h| h.id == *id).cloned()));
        let has_saved = saved.as_ref().and_then(|h| h.profiles.iter().find(|p| p.id == profile.id)).is_some_and(|p| p.has_saved_password);
        profile.has_saved_password = has_saved;
        let host = Host {
            id: saved.map(|h| h.id).unwrap_or_default(),
            name: profile.hostname.clone(),
            description: String::new(),
            notes: String::new(),
            tags: vec![],
            workspace_id: None,
            pinned: false,
            default_profile_id: profile.id.clone(),
            profiles: vec![profile.clone()],
            created_at: 0,
            updated_at: 0,
            last_connected_at: None,
            last_result: None,
            config_origin: None,
        };
        self.check_references(&host)?;
        let mut hops = self.route(&host, &profile, req.password)?;
        if let Some(target) = hops.last_mut() {
            if !has_saved {
                // Offering to remember a password makes no sense before the host exists.
                target.saved_as = None;
            }
        }
        let (controls, _input) = self.register(&req.session_id, 80, 24)?;
        let ui = Ui::new(sink, self.prompts.clone(), controls.cancel.clone());
        let result = connect::connect(&hops, &self.known, &ui, &self.auth_context()).await;
        self.sessions.lock().unwrap().remove(&req.session_id);
        let conn = result?;
        let info = conn.info.clone();
        conn.close().await;
        Ok(info)
    }

    fn controls(&self, id: &str) -> Option<Arc<Controls>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    pub async fn write(&self, id: &str, data: Bytes) -> Result<()> {
        let c = self.controls(id).ok_or_else(|| AppError::not_found("session"))?;
        c.input.send(Input::Data(data)).await.map_err(|_| AppError::not_found("session"))
    }

    pub fn resize(&self, id: &str, cols: u32, rows: u32) {
        if let Some(c) = self.controls(id) {
            *c.size.lock().unwrap() = (cols.clamp(2, 1000), rows.clamp(1, 1000));
            // If the queue is full, a later resize or the next one through will carry the size.
            let _ = c.input.try_send(Input::Resize);
        }
    }

    pub fn drawn(&self, id: &str, bytes: usize) {
        if let Some(c) = self.controls(id) {
            c.backlog.drawn(bytes);
        }
    }

    pub fn close_session(&self, id: &str) {
        if let Some(c) = self.controls(id) {
            c.cancel.cancel();
        }
    }

    pub fn open_sessions(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    /// Hangs up everything and waits briefly for the goodbyes to be sent.
    pub async fn close_all(&self) {
        for c in self.sessions.lock().unwrap().values() {
            c.cancel.cancel();
        }
        for _ in 0..40 {
            if self.open_sessions() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    // ---- history ----------------------------------------------------------------------------

    fn record_start(&self, entry: &HistoryEntry) {
        let e = HistoryEntry { ok: true, ..entry.clone() };
        let at = now_ms();
        let _ = self.store.write(|db| {
            if let Some(h) = db.hosts.iter_mut().find(|h| h.id == e.host_id) {
                h.last_connected_at = Some(at);
                h.last_result = Some(LastResult { ok: true, at, message: None });
            }
            push_history(db, e);
            Ok(())
        });
        self.platform.changed();
    }

    fn record_end(&self, id: &str, message: Option<String>) {
        let _ = self.store.write(|db| {
            if let Some(e) = db.history.iter_mut().find(|e| e.id == id) {
                e.ended_at = Some(now_ms());
                e.message = message;
            }
            Ok(())
        });
        self.platform.changed();
    }

    fn record_failure(&self, mut entry: HistoryEntry, error: &AppError) {
        if error.code == Code::Cancelled {
            return;
        }
        let at = now_ms();
        entry.ended_at = Some(at);
        entry.message = Some(error.message.clone());
        let _ = self.store.write(|db| {
            if let Some(h) = db.hosts.iter_mut().find(|h| h.id == entry.host_id) {
                h.last_result = Some(LastResult { ok: false, at, message: Some(error.message.clone()) });
            }
            push_history(db, entry);
            Ok(())
        });
        self.platform.changed();
    }
}

fn push_history(db: &mut Database, e: HistoryEntry) {
    const KEEP: usize = 200;
    db.history.insert(0, e);
    db.history.truncate(KEEP);
}

pub fn unlock_error(u: keys::Unlock) -> AppError {
    match u {
        keys::Unlock::NeedsPassphrase => AppError::new(Code::KeyEncrypted, "This key needs its passphrase."),
        keys::Unlock::WrongPassphrase => AppError::new(Code::KeyEncrypted, "That passphrase does not unlock this key."),
        keys::Unlock::Failed(e) => e,
    }
}

fn enter(trail: &mut Vec<(String, String)>, h: &Host, p: &Profile) -> Result<()> {
    let here = (h.id.clone(), p.id.clone());
    if trail.contains(&here) {
        return Err(AppError::invalid(format!("The jump hosts go in a circle: \u{201c}{}\u{201d} leads back to itself.", h.name))
            .hint("Choose a different jump host."));
    }
    trail.push(here);
    Ok(())
}

fn jump_target<'a>(db: &'a Database, own: &'a Host, host_id: &str, profile_id: Option<&str>) -> Result<(&'a Host, &'a Profile)> {
    let h = if own.id == host_id { Some(own) } else { db.hosts.iter().find(|h| h.id == host_id) };
    let h = h.ok_or_else(|| AppError::invalid("A jump host for this connection has been deleted.").hint("Edit the host and choose another."))?;
    let p = h.profile(profile_id).or_else(|| h.profile(None));
    Ok((h, p.ok_or_else(|| AppError::not_found("profile"))?))
}

fn jump_trail(db: &Database, h: &Host, p: &Profile, trail: &mut Vec<(String, String)>) -> Result<()> {
    enter(trail, h, p)?;
    for j in &p.jumps {
        if let Jump::Host { host_id, profile_id } = j {
            let (jh, jp) = jump_target(db, h, host_id, profile_id.as_deref())?;
            jump_trail(db, jh, jp, trail)?;
        }
    }
    trail.pop();
    Ok(())
}

fn add_hops(db: &Database, h: &Host, p: &Profile, trail: &mut Vec<(String, String)>, out: &mut Vec<Hop>) -> Result<()> {
    enter(trail, h, p)?;
    let key = p.key_id.as_ref().and_then(|id| db.keys.iter().find(|k| k.id == *id)).cloned();
    if p.auth == AuthMethod::Key && key.is_none() {
        return Err(AppError::new(Code::KeyMissing, format!("No key is chosen for \u{201c}{}\u{201d}.", h.name)).hint("Edit the host and choose one."));
    }
    let timeout = Duration::from_secs(p.advanced.connect_timeout_secs.into());
    let keepalive = (p.advanced.keepalive_secs > 0).then(|| Duration::from_secs(p.advanced.keepalive_secs.into()));
    for j in &p.jumps {
        match j {
            Jump::Host { host_id, profile_id } => {
                let (jh, jp) = jump_target(db, h, host_id, profile_id.as_deref())?;
                add_hops(db, jh, jp, trail, out)?;
            }
            Jump::Address { hostname, port, username } => out.push(Hop {
                label: hostname.clone(),
                hostname: hostname.clone(),
                port: *port,
                username: username.clone().unwrap_or_else(|| p.username.clone()),
                auth: if key.is_some() { AuthMethod::Key } else { AuthMethod::Agent },
                key: key.clone(),
                timeout,
                keepalive,
                saved_as: None,
                has_saved_password: false,
                given_password: None,
            }),
        }
    }
    if out.len() > 16 {
        return Err(AppError::invalid("This connection passes through too many machines."));
    }
    out.push(Hop {
        label: h.name.clone(),
        hostname: p.hostname.clone(),
        port: p.port,
        username: p.username.clone(),
        auth: p.auth,
        key,
        timeout,
        keepalive,
        saved_as: Some((h.id.clone(), p.id.clone())),
        has_saved_password: p.has_saved_password,
        given_password: None,
    });
    trail.pop();
    Ok(())
}

/// Wipes the plain copy once it has been handed on.
pub fn secret(s: String) -> Secret {
    Zeroizing::new(s)
}
