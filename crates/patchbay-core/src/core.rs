//! The application: saved state plus live sessions.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use russh::Channel;
use russh::client::Msg;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::agent::Agent;
use crate::containers;
use crate::databases;
use crate::error::{AppError, Code, Result};
use crate::external;
use crate::keys::{self, KeyView};
use crate::known_hosts::KnownHosts;
use crate::model::*;
use crate::secrets::{Secret, SecretStore, database_account, passphrase_account, password_account, profile_accounts, sudo_account, user_account};
use crate::session::access::{self, Access};
use crate::session::auth::{AuthContext, Gate, SavedFlags};
use crate::session::connect::{self, Connection, Hop, Identity};
use crate::session::files::{self, Files};
use crate::session::ftp::{self, Site};
use crate::session::here;
use crate::session::prompt::{Answer, Prompts, Question, Ui};
use crate::session::shell::{self, Backlog, Controls, End, Input, Start};
use crate::session::reach::{self, Place, Way};
use crate::session::telnet::{self, Telnet};
use crate::session::tls::Vouched;
use crate::session::{ConnectionInfo, Event, Sink, Stage, forward, install, local, serial, stats, switch, x11};
use crate::store::Store;
use crate::validate;

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub ssh_dir: PathBuf,
    pub data_dir: PathBuf,
    pub downloads: PathBuf,
    pub system_known_hosts: Vec<PathBuf>,
}

impl Paths {
    pub fn standard(data_dir: PathBuf) -> Result<Self> {
        let home = dirs::home_dir().ok_or_else(|| AppError::new(Code::Io, "Your home folder could not be found."))?;
        Ok(Self {
            ssh_dir: home.join(".ssh"),
            // On Windows people move this folder to another drive, and the system knows where.
            downloads: dirs::download_dir().filter(|_| cfg!(windows)).unwrap_or_else(|| home.join("Downloads")),
            home,
            data_dir,
            system_known_hosts: vec![if cfg!(windows) {
                let shared = std::env::var_os("ProgramData").map_or_else(|| r"C:\ProgramData".into(), PathBuf::from);
                shared.join(r"ssh\ssh_known_hosts")
            } else {
                "/etc/ssh/ssh_known_hosts".into()
            }],
        })
    }
}

pub type Later<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// What the operating system provides. File choices are made here, on the trusted side, so the
/// UI can never name an arbitrary path.
pub trait Platform: Send + Sync {
    fn pick_key_file(&self, start_in: &Path) -> Later<Option<PathBuf>>;
    fn save_file(&self, title: &str, suggested: &str) -> Later<Option<PathBuf>>;
    /// Files, or folders, to send to a server.
    fn pick_files(&self, _folders: bool) -> Later<Vec<PathBuf>> {
        Box::pin(async { vec![] })
    }
    fn pick_folder(&self) -> Later<Option<PathBuf>> {
        Box::pin(async { None })
    }
    /// Moves files to the Bin, from where the user can bring them back.
    fn discard(&self, _paths: Vec<PathBuf>) -> Later<Result<()>> {
        Box::pin(async { Err(AppError::not_found("Bin")) })
    }
    fn pick_backup(&self) -> Later<Option<PathBuf>> {
        Box::pin(async { None })
    }
    /// Asks in a system dialog, which the page cannot answer for the user.
    fn confirm(&self, _title: &str, _message: &str, _yes: &str) -> Later<bool> {
        Box::pin(async { false })
    }
    /// Touch ID or the login password on a Mac, Windows Hello on Windows.
    fn can_prove_owner(&self) -> bool {
        false
    }
    fn prove_owner(&self, _reason: &str) -> Later<bool> {
        Box::pin(async { false })
    }
    /// Opens a file in the default text editor, never in the app its name suggests.
    fn edit_text(&self, _path: &Path) -> Result<()> {
        Err(AppError::not_found("text editor"))
    }
    fn copy_text(&self, text: &str) -> Result<()>;
    /// The same for a password: clipboard histories are asked to skip it, and it is gone after a minute.
    fn copy_secret(&self, text: &str) -> Result<()> {
        self.copy_text(text)
    }
    fn read_text(&self) -> Result<String>;
    /// Opens the share sheet. `at` is where the button is, in window coordinates.
    fn share_text(&self, text: &str, at: (f64, f64)) -> Result<()>;
    fn can_share(&self) -> bool;
    fn reveal(&self, path: &Path) -> Result<()>;
    fn open_url(&self, url: &str) -> Result<()>;
    /// Where GitHub leads from `updates::LATEST`.
    fn fetch_release(&self) -> Later<Option<String>> {
        Box::pin(async { None })
    }
    /// Whether this copy can replace itself with a newer one.
    fn can_update(&self) -> bool {
        false
    }
    /// Puts a newer version in place and starts it. Comes back only if that did not work.
    fn update(&self, _version: String) -> Later<Result<()>> {
        Box::pin(async { Err(AppError::not_found("installed app")) })
    }
    /// "on", "off", "ask" if the user has not been asked yet, or "none" where there are none.
    fn notifications(&self) -> Later<&'static str> {
        Box::pin(async { "none" })
    }
    /// Has the system ask the user. It does so once, and after that only its settings can change it.
    fn allow_notifications(&self) -> Later<bool> {
        Box::pin(async { false })
    }
    /// Says whether it was shown.
    fn notify(&self, _note: Note) -> Later<bool> {
        Box::pin(async { false })
    }
    fn open_notification_settings(&self) -> Result<()> {
        Err(AppError::not_found("notification settings"))
    }
    /// Where programs on a server can show their windows.
    fn display(&self) -> Option<x11::Display> {
        x11::Display::from_env()
    }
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

/// A notification of the system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub title: String,
    pub body: String,
    /// Comes back to the UI when the user clicks it.
    pub about: String,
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
    /// Files chosen or dropped for upload, under a token the UI can name.
    pub(crate) chosen: Mutex<HashMap<String, Vec<PathBuf>>>,
    links: Mutex<Vec<Weak<Connection>>>,
    /// Held while a system dialog is open, so the same question is never asked twice at once.
    asking: tokio::sync::Mutex<()>,
    owner_seen: Mutex<Option<Instant>>,
    /// Saved passwords that were turned down, so the user is asked instead the next time.
    turned_down: Mutex<HashSet<String>>,
}

/// How long one Touch ID check counts for.
const OWNER_FOR: Duration = Duration::from_secs(300);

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
    pub can_touch_id: bool,
    pub can_update: bool,
    pub terminals: Vec<TerminalApp>,
    pub forwards: Vec<Forward>,
    pub commands: Vec<SavedCommand>,
    pub databases: Vec<SavedDatabase>,
    pub access: Vec<Access>,
    pub approved_programs: Vec<String>,
    pub certificates: Vec<Certificate>,
    pub open_tabs: Vec<OpenTab>,
    pub ssh_dir: String,
    pub local_user: String,
    pub computer_name: String,
    pub notice: Option<String>,
    pub version: &'static str,
}

/// What a session is for.
#[derive(Clone, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Purpose {
    #[default]
    Shell,
    /// A terminal on this computer.
    Local,
    /// A shell in a container, or its log.
    Container {
        id: String,
        #[serde(default)]
        logs: bool,
    },
    /// One command, without a terminal.
    Run { command: String },
    /// The files of a server, or of this computer if no host is given.
    Files,
    /// The files of a server the way another of its users sees them, such as root.
    FilesAs { user: String, via: Via },
    /// How busy it is, read every few seconds.
    Stats {
        #[serde(default)]
        every: Option<u64>,
    },
    /// A saved database, in its own client on the server.
    Database { id: String },
    Forward { id: String },
    /// Puts a key on the server, proves that it works, then uses it for this host.
    Install {
        key_id: String,
        /// Take this key off the server afterwards.
        #[serde(default)]
        replaces: Option<String>,
    },
    /// Lists the keys that open this account, after taking one away or putting one back.
    Access {
        /// The fingerprint of a key.
        #[serde(default)]
        remove: Option<String>,
        /// A line of the key file.
        #[serde(default)]
        restore: Option<String>,
    },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub session_id: String,
    #[serde(default)]
    pub host_id: String,
    #[serde(default)]
    pub purpose: Purpose,
    /// Use a connection to the same place that is already open, if there is one.
    #[serde(default)]
    pub share: bool,
    /// Which tmux session to use, so that each terminal gets its own.
    #[serde(default)]
    pub slot: u16,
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

/// Certificates that the user has said yes to.
struct Certificates(Weak<Core>);

impl Vouched for Certificates {
    fn known(&self, host: &str, port: u16) -> Option<String> {
        self.0.upgrade()?.store.read(|db| db.certificates.iter().find(|c| c.is_for(host, port)).map(|c| c.fingerprint.clone()))
    }

    fn trust(&self, host: &str, port: u16, fingerprint: &str) -> Result<()> {
        let Some(core) = self.0.upgrade() else { return Ok(()) };
        core.store.write(|db| {
            db.certificates.retain(|c| !c.is_for(host, port));
            db.certificates.push(Certificate { hostname: host.into(), port, fingerprint: fingerprint.into() });
            Ok(())
        })?;
        core.platform.changed();
        Ok(())
    }
}

struct Owner(Weak<Core>);

impl Gate for Owner {
    fn pass(&self) -> Later<Result<()>> {
        let core = self.0.upgrade();
        Box::pin(async move {
            match core {
                Some(c) if c.store.read(|db| db.settings.touch_id) => c.prove_owner().await,
                _ => Ok(()),
            }
        })
    }
}

/// Everything decided before a session starts.
struct Plan {
    host: Host,
    profile: Profile,
    hops: Vec<Hop>,
    purpose: Purpose,
    share: bool,
    slot: u16,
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
            chosen: Mutex::default(),
            links: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
            owner_seen: Mutex::default(),
            turned_down: Mutex::default(),
        });
        files::tidy_edits(&core.edit_dir());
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
            can_touch_id: self.platform.can_prove_owner(),
            can_update: self.platform.can_update(),
            terminals: self.platform.terminals(),
            forwards: db.forwards.clone(),
            commands: db.commands.clone(),
            databases: db.databases.clone(),
            access: db.access.clone(),
            approved_programs: db.approved_programs.clone(),
            certificates: db.certificates.clone(),
            open_tabs: db.open_tabs.clone(),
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
    pub fn save_host(&self, draft: Host, passwords: HashMap<String, Secret>) -> Result<Host> {
        self.save_host_with(draft, passwords, HashMap::new())
    }

    /// The passwords are by profile. An empty one forgets what is saved.
    pub fn save_host_with(&self, mut draft: Host, passwords: HashMap<String, Secret>, sudo: HashMap<String, Secret>) -> Result<Host> {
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
            let before = old.as_ref().and_then(|o| o.profiles.iter().find(|x| x.id == p.id));
            p.has_saved_password = before.is_some_and(|x| x.has_saved_password);
            p.users = before.map(|x| x.users.clone()).unwrap_or_default();
            p.has_saved_sudo = before.is_some_and(|x| x.has_saved_sudo);
            p.last_address = before.filter(|x| x.hostname == p.hostname).and_then(|x| x.last_address.clone());
            for (given, account, saved) in [
                (passwords.get(&p.id), password_account(&draft.id, &p.id), &mut p.has_saved_password),
                (sudo.get(&p.id), sudo_account(&draft.id, &p.id), &mut p.has_saved_sudo),
            ] {
                match given {
                    Some(s) if s.is_empty() => {
                        self.secrets.delete(&account)?;
                        *saved = false;
                    }
                    Some(s) => {
                        self.secrets.set(&account, s)?;
                        *saved = true;
                    }
                    None => {}
                }
            }
        }
        // Passwords of profiles that were removed should not linger.
        for account in old.iter().flat_map(|o| &o.profiles).filter(|p| !seen.contains(&p.id)).flat_map(|p| profile_accounts(&draft.id, p)) {
            let _ = self.secrets.delete(&account);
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
            db.forwards.retain(|f| f.host_id != id);
            db.open_tabs.retain(|t| t.host_id != id);
            db.access.retain(|a| a.host_id != id);
            let gone: Vec<String> = db.databases.extract_if(.., |d| d.host_id == id).map(|d| database_account(&d.id)).collect();
            let host = db.hosts.remove(i);
            if let Some(o) = &host.config_origin {
                // Otherwise the next look at the config file would bring it straight back.
                db.ignored_aliases.push(o.alias.clone());
            }
            Ok((host, gone))
        })?;
        let (removed, databases) = removed;
        for account in removed.profiles.iter().flat_map(|p| profile_accounts(&removed.id, p)).chain(databases) {
            let _ = self.secrets.delete(&account);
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
                (p.has_saved_password, p.has_saved_sudo) = (false, false);
                p.users.iter_mut().for_each(|u| u.has_saved_password = false);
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
            if !p.jumps.is_empty() || !p.proxy_command.is_empty() {
                let through = if p.jumps.is_empty() { "a proxy command" } else { "a jump host" };
                let message = Some(format!("Only reachable through {through}, so it was not checked."));
                return Probe { host_id: h.id, reachable: false, millis: None, message };
            }
            if p.protocol == Protocol::Serial {
                let there = serial::present(&p.hostname);
                let message = (!there).then(|| "It is not plugged in.".into());
                return Probe { host_id: h.id, reachable: there, millis: None, message };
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
            None if k.has_saved_passphrase => self.saved_secret(&passphrase_account(&k.id)).await?,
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
        AuthContext { agent: self.agent.clone(), secrets: self.secrets.clone(), flags: Arc::new(Flags(Arc::downgrade(self))), gate: Arc::new(Owner(Arc::downgrade(self))) }
    }

    /// Touch ID or the login password. One check counts for a few minutes.
    pub async fn prove_owner(&self) -> Result<()> {
        let _one = self.asking.lock().await;
        if self.owner_seen.lock().unwrap().is_some_and(|t| t.elapsed() < OWNER_FOR) {
            return Ok(());
        }
        if cfg!(windows) && !self.platform.can_prove_owner() {
            return Err(AppError::new(Code::NotAllowed, "Windows Hello is not set up, so saved passwords stayed locked.").hint("Set it up in Windows Settings, under Accounts, Sign-in options."));
        }
        if !self.platform.prove_owner("use a saved password").await {
            return Err(AppError::new(Code::NotAllowed, "You were not recognised, so saved passwords stayed locked."));
        }
        *self.owner_seen.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    /// A saved secret, after the Touch ID check if that is switched on.
    pub async fn saved_secret(&self, account: &str) -> Result<Option<Secret>> {
        if self.store.read(|db| db.settings.touch_id) {
            self.prove_owner().await?;
        }
        self.secrets.get(account)
    }

    /// Both ways need the owner, or anyone at the keyboard could switch the check off.
    pub async fn set_touch_id(&self, on: bool) -> Result<()> {
        *self.owner_seen.lock().unwrap() = None;
        self.prove_owner().await?;
        self.store.write(|db| {
            db.settings.touch_id = on;
            Ok(())
        })
    }

    /// Terminals on this computer are switched on in a system dialog, so nothing in the page can.
    pub async fn set_local_terminal(&self, on: bool) -> Result<()> {
        let _one = self.asking.lock().await;
        if on == self.store.read(|db| db.settings.local_terminal) {
            return Ok(());
        }
        let ask = "Patchbay will be able to open terminals on this computer, with everything your account can do. You can switch this off in Settings.";
        if on && !self.platform.confirm(if cfg!(windows) { "Allow terminals on this PC?" } else { "Allow terminals on this Mac?" }, ask, "Allow").await {
            return Err(AppError::new(Code::NotAllowed, "Terminals on this computer are switched off."));
        }
        self.store.write(|db| {
            db.settings.local_terminal = on;
            Ok(())
        })?;
        self.platform.changed();
        Ok(())
    }

    /// A proxy command runs on this computer, so each one is shown and agreed to once.
    async fn allow_programs(&self, hops: &[Hop]) -> Result<()> {
        for h in hops {
            let Some(c) = &h.proxy_command else { continue };
            let _one = self.asking.lock().await;
            if self.store.read(|db| db.approved_programs.contains(c)) {
                continue;
            }
            let text = format!("To reach \u{201c}{}\u{201d}, Patchbay has to run this on your computer:\n\n{c}\n\nAllow it only if you know what it does.", h.label);
            if !self.platform.confirm("Run this proxy command?", &text, "Run It").await {
                return Err(AppError::new(Code::NotAllowed, "The proxy command was not allowed to run.").hint("Edit the host to change or remove it."));
            }
            self.store.write(|db| {
                db.approved_programs.push(c.clone());
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(crate) fn edit_dir(&self) -> PathBuf {
        self.paths.data_dir.join("edit")
    }

    /// Works out every machine on the way to a profile, target last.
    fn route(&self, host: &Host, profile: &Profile, password: Option<Secret>) -> Result<Vec<Hop>> {
        self.store.read(|db| {
            let mut hops = vec![];
            let mut trail = vec![];
            add_hops(db, host, profile, &mut trail, &mut hops)?;
            if let Some(target) = hops.last_mut().filter(|_| profile.protocol == Protocol::Ssh) {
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
            link: Mutex::default(),
            files: Mutex::default(),
            account: Mutex::default(),
            unproven: Mutex::default(),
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
        if let Some(k) = key_id.filter(|_| profile.protocol == Protocol::Ssh) {
            self.key(&k)?;
            profile.auth = AuthMethod::Key;
            profile.key_id = Some(k);
        }
        Ok((host, profile))
    }

    /// Opens the connection in another terminal app. Returns that app's name.
    pub async fn open_external(&self, app: &str, host_id: &str, profile_id: Option<&str>, key_id: Option<String>) -> Result<String> {
        let app = self.platform.terminals().into_iter().find(|t| t.id == app).ok_or_else(|| {
            AppError::new(Code::NotFound, "That terminal app is not installed.").hint("Choose another one in Settings.")
        })?;
        let (host, profile) = self.choose(host_id, profile_id, key_id)?;
        only_ssh(&profile, "Another terminal app")?;
        let hops = self.route(&host, &profile, None)?;
        self.allow_programs(&hops).await?;
        let config = external::config(&hops, &profile.advanced, &self.known.user_file)?;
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
        if matches!(req.purpose, Purpose::Files) && req.host_id.is_empty() {
            let (controls, _) = self.register(&req.session_id, req.cols, req.rows)?;
            let core = self.clone();
            tokio::spawn(async move {
                let ready = || sink.event(Event::Connected { info: ConnectionInfo { hops: 0, ..Default::default() } });
                let end = files::run_here(&core.paths.home, &controls.files, &controls.cancel, &sink, ready).await;
                sink.event(match end {
                    Ok(_) => Event::Closed { exit_status: None, by_user: true },
                    Err(error) => Event::Failed { error, was_connected: false },
                });
                core.sessions.lock().unwrap().remove(&req.session_id);
            });
            return Ok(());
        }
        if matches!(req.purpose, Purpose::Local) {
            let (controls, input) = self.register(&req.session_id, req.cols, req.rows)?;
            let core = self.clone();
            tokio::spawn(async move {
                core.run_local(&controls, input, &sink).await;
                core.sessions.lock().unwrap().remove(&req.session_id);
            });
            return Ok(());
        }
        let (host, profile) = self.choose(&req.host_id, req.profile_id.as_deref(), req.key_id)?;
        let hops = self.route(&host, &profile, None)?;
        // Mistakes that can be seen now are reported now.
        match (&req.purpose, profile.protocol) {
            (Purpose::Files, Protocol::Ftp) => {}
            (Purpose::Shell, Protocol::Ftp) => return Err(AppError::invalid("FTP has no terminal, only files.")),
            (Purpose::Shell, _) => {}
            _ => only_ssh(&profile, "This")?,
        }
        match &req.purpose {
            Purpose::Container { id, .. } => drop(containers::shell(id)?),
            Purpose::Forward { id } => drop(self.forward(id)?),
            Purpose::Database { id } => drop(self.database(id)?),
            Purpose::Run { command } if command.trim().is_empty() => return Err(AppError::invalid("Enter a command to run.")),
            Purpose::FilesAs { user, .. } => drop(validate::username(user)?),
            _ => {}
        }
        let (controls, input) = self.register(&req.session_id, req.cols, req.rows)?;
        if matches!(req.purpose, Purpose::Shell) {
            *controls.account.lock().unwrap() = Some((host.id.clone(), profile.id.clone()));
        }
        let core = self.clone();
        let plan = Plan { host, profile, hops, purpose: req.purpose, share: req.share, slot: req.slot };
        tokio::spawn(async move {
            core.run_session(plan, controls, input, sink).await;
            core.sessions.lock().unwrap().remove(&req.session_id);
        });
        Ok(())
    }

    async fn run_local(self: &Arc<Self>, controls: &Arc<Controls>, input: mpsc::Receiver<Input>, sink: &Arc<dyn Sink>) {
        let started = AtomicBool::new(false);
        let work = async {
            self.set_local_terminal(true).await?;
            local::run(&self.paths.home, controls, input, sink, || {
                started.store(true, Ordering::Relaxed);
                sink.event(Event::Connected { info: ConnectionInfo { hops: 0, ..Default::default() } });
            })
            .await
        };
        sink.event(match work.await {
            Ok(End::Exited(exit_status)) => Event::Closed { exit_status, by_user: false },
            Ok(_) => Event::Closed { exit_status: None, by_user: true },
            Err(error) => Event::Failed { error, was_connected: started.load(Ordering::Relaxed) },
        });
    }

    async fn run_session(self: &Arc<Self>, plan: Plan, controls: Arc<Controls>, input: mpsc::Receiver<Input>, sink: Arc<dyn Sink>) {
        // Only terminals count as visits to a host, and files where there is nothing else.
        let entry = (matches!(plan.purpose, Purpose::Shell) || plan.profile.protocol == Protocol::Ftp).then(|| HistoryEntry {
            id: new_id(),
            host_id: plan.host.id.clone(),
            profile_id: plan.profile.id.clone(),
            key_id: plan.profile.key_id.clone().filter(|_| plan.profile.auth == AuthMethod::Key),
            started_at: now_ms(),
            ended_at: None,
            ok: false,
            message: None,
            opened_in: None,
        });
        let started = AtomicBool::new(false);
        let ready = |info: &ConnectionInfo| {
            started.store(true, Ordering::Relaxed);
            if let Some(e) = &entry {
                self.record_start(e);
            }
            self.remember_address(&plan.host.id, &plan.profile, info);
            sink.event(Event::Connected { info: info.clone() });
        };
        let result = if plan.profile.protocol == Protocol::Ssh {
            self.serve(&plan, &controls, input, &sink, ready).await
        } else {
            self.serve_plain(&plan, &controls, input, &sink, ready).await
        };
        let was_connected = started.load(Ordering::Relaxed);
        let (event, trouble) = match result {
            Ok(End::Exited(exit_status)) => (Event::Closed { exit_status, by_user: false }, None),
            Ok(End::ByUser) => (Event::Closed { exit_status: None, by_user: true }, None),
            Ok(End::Lost(why)) => {
                let error = AppError::new(Code::ConnectionLost, why.clone()).hint("Reconnect when the network is back.");
                (Event::Failed { error, was_connected }, Some(why))
            }
            Err(error) => {
                if let (Some(e), false) = (&entry, was_connected) {
                    self.record_failure(e.clone(), &error);
                }
                let why = error.message.clone();
                (Event::Failed { error, was_connected }, Some(why))
            }
        };
        if let (Some(e), true) = (&entry, was_connected) {
            self.record_end(&e.id, trouble);
        }
        sink.event(event);
    }

    /// A signed-in connection for this plan, with a session channel on it if one is needed.
    async fn link(self: &Arc<Self>, plan: &Plan, channel: bool, ui: &Ui) -> Result<(Arc<Connection>, Option<Channel<Msg>>)> {
        let key_id = plan.profile.key_id.clone().filter(|_| plan.profile.auth == AuthMethod::Key);
        let identity = Identity { host_id: plan.host.id.clone(), profile_id: plan.profile.id.clone(), key_id };
        let open = async |c: &Arc<Connection>| {
            if !channel {
                return Ok(None);
            }
            // Servers limit how many of these one connection may have, usually to ten.
            match tokio::time::timeout(Duration::from_secs(10), c.target().channel_open_session()).await {
                Ok(Ok(ch)) => Ok(Some(ch)),
                _ => Err(AppError::new(Code::ChannelRefused, "Signed in, but the server refused to open a session.")
                    .hint("This account may only be allowed to transfer files or forward ports.")),
            }
        };
        if plan.share {
            let live: Vec<Arc<Connection>> = self.links.lock().unwrap().iter().filter_map(Weak::upgrade).filter(|c| c.identity == identity && !c.is_dead()).collect();
            for c in live {
                if let Ok(ch) = open(&c).await {
                    return Ok((c, ch));
                }
                release(c).await;
            }
        }
        self.allow_programs(&plan.hops).await?;
        let mut conn = connect::connect(&plan.hops, &self.known, ui, &self.auth_context()).await?;
        conn.identity = identity;
        let conn = Arc::new(conn);
        match open(&conn).await {
            Ok(ch) => {
                let mut links = self.links.lock().unwrap();
                links.retain(|w| w.strong_count() > 0);
                links.push(Arc::downgrade(&conn));
                drop(links);
                Ok((conn, ch))
            }
            Err(e) => {
                conn.close().await;
                Err(e)
            }
        }
    }

    async fn serve(
        self: &Arc<Self>,
        plan: &Plan,
        controls: &Arc<Controls>,
        input: mpsc::Receiver<Input>,
        sink: &Arc<dyn Sink>,
        ready: impl FnOnce(&ConnectionInfo),
    ) -> Result<End> {
        let ui = Ui::new(sink.clone(), self.prompts.clone(), controls.cancel.clone());
        let wants_channel = !matches!(plan.purpose, Purpose::Forward { .. } | Purpose::Install { .. } | Purpose::Access { .. } | Purpose::FilesAs { .. });
        let (conn, channel) = tokio::select! {
            r = self.link(plan, wants_channel, &ui) => r?,
            () = controls.cancel.cancelled() => return Err(AppError::cancelled()),
        };
        *controls.link.lock().unwrap() = Arc::downgrade(&conn);
        let label = plan.host.name.clone();
        sink.event(Event::Stage { stage: Stage::OpeningShell, hop: plan.hops.len(), hops: plan.hops.len(), label });
        let info = conn.info.clone();
        let ready = || ready(&info);
        let stop = &controls.cancel;
        let result = match (&plan.purpose, channel) {
            (Purpose::Forward { id }, _) => match self.forward(id) {
                Ok(f) => forward::run(&conn, &f, stop, sink, ready).await,
                Err(e) => Err(e),
            },
            (Purpose::Install { key_id, replaces }, _) => tokio::select! {
                r = self.install(plan, &conn, key_id, replaces.as_deref(), &ui) => r.map(|()| End::Exited(Some(0))),
                () = stop.cancelled() => Err(AppError::cancelled()),
            },
            (Purpose::Access { remove, restore }, _) => tokio::select! {
                r = self.access(plan, &conn, remove.as_deref(), restore.as_deref(), &ui) => r.map(|()| End::Exited(Some(0))),
                () = stop.cancelled() => Err(AppError::cancelled()),
            },
            (Purpose::FilesAs { user, via }, _) => {
                let mut passwords = Passwords { core: self, plan, ui: &ui, user, via: *via, fresh: true, asked: 0, keep: None };
                let opened = tokio::select! {
                    r = switch::open(&conn, *via, user, &mut passwords) => r,
                    () = stop.cancelled() => Err(AppError::cancelled()),
                };
                match opened {
                    Ok(sftp) => {
                        let keep = passwords.keep.take();
                        self.remember_user(plan, user, *via, keep, &ui);
                        files::run_as(&conn, sftp, (&plan.host.id, format!("{} as {user}", plan.host.name)), &controls.files, stop, sink, ready).await
                    }
                    Err(e) => Err(e),
                }
            }
            (Purpose::Files, Some(ch)) => files::run(&conn, ch, (&plan.host.id, &plan.host.name), &controls.files, stop, sink, ready).await,
            (Purpose::Stats { every }, Some(ch)) => stats::run(&conn, ch, *every, stop, sink, ready).await,
            (Purpose::Database { id }, Some(ch)) => self.open_database(plan, id, (&conn, ch), controls, input, &ui, ready).await,
            (purpose, Some(ch)) => {
                let advanced = &plan.profile.advanced;
                if advanced.forward_agent && matches!(purpose, Purpose::Shell)
                    && let Some(socket) = &self.agent.socket {
                        conn.offer_agent(socket.clone());
                    }
                if advanced.forward_x11 && matches!(purpose, Purpose::Shell) {
                    match self.platform.display() {
                        Some(d) => conn.offer_display(d),
                        None if cfg!(windows) => sink.event(Event::Notice { message: "Programs on this server can show their windows here only through an X server, such as VcXsrv, which is free. Start it on this PC, then connect again.".into() }),
                        None => sink.event(Event::Notice { message: "Windows from this server need XQuartz, which is free from xquartz.org. Install it, then log out of your Mac and back in.".into() }),
                    }
                }
                let start = match purpose {
                    Purpose::Container { id, logs: false } => containers::shell(id).map(Start::Terminal),
                    Purpose::Container { id, logs: true } => containers::logs(id).map(Start::Terminal),
                    Purpose::Run { command } => Ok(Start::Plain(command.clone())),
                    _ => Ok(Start::Shell { tmux: advanced.tmux.then(|| tmux_name(plan.slot)) }),
                };
                match start {
                    // Settings such as the startup command belong to the host's own shell.
                    Ok(s @ Start::Shell { .. }) => shell::run(&conn, ch, s, advanced, controls, input, sink, ready).await,
                    Ok(s) => shell::run(&conn, ch, s, &Advanced::default(), controls, input, sink, ready).await,
                    Err(e) => Err(e),
                }
            }
            (_, None) => Err(AppError::new(Code::Internal, "The session could not be opened.")),
        };
        release(conn).await;
        result
    }

    fn database(&self, id: &str) -> Result<SavedDatabase> {
        self.store.read(|db| db.databases.iter().find(|d| d.id == id).cloned()).ok_or_else(|| AppError::not_found("database"))
    }

    /// Runs the client of a database on the server and signs in to it.
    #[allow(clippy::too_many_arguments)]
    async fn open_database(
        self: &Arc<Self>,
        plan: &Plan,
        id: &str,
        (conn, channel): (&Arc<Connection>, Channel<Msg>),
        controls: &Arc<Controls>,
        input: mpsc::Receiver<Input>,
        ui: &Ui,
        ready: impl FnOnce(),
    ) -> Result<End> {
        let d = self.database(id)?;
        let (host, profile) = (&plan.host, &plan.profile);
        let account = database_account(&d.id);
        let mut keep = false;
        let work = async {
            let sudo = match d.sign_in {
                // In a container the user is chosen by Docker, and nobody asks.
                DbSignIn::System if d.container.is_empty() && (profile.has_saved_sudo || profile.has_saved_password) => self.saved_secret(&self.sudo_secret(&host.id, profile)).await?,
                _ => None,
            };
            if d.sign_in != DbSignIn::Password {
                return Ok((sudo, None));
            }
            let refused = self.turned_down.lock().unwrap().contains(&account);
            if d.has_saved_password && !refused && let Some(p) = self.saved_secret(&account).await? {
                return Ok((sudo, Some(p)));
            }
            let reason = if refused { "The last password was not accepted.".to_string() } else { format!("{} asks for this password.", d.kind.name()) };
            let who = if d.username.is_empty() { d.name.clone() } else { d.username.clone() };
            let q = Question::Password { username: who, host: format!("{} on {}", d.name, host.name), reason: Some(reason), can_save: true };
            match ui.ask(q).await? {
                Answer::Secret { value, remember } => {
                    keep = remember;
                    Ok((sudo, Some(value)))
                }
                _ => Err(AppError::cancelled()),
            }
        };
        let (sudo, password) = tokio::select! {
            r = work => r?,
            () = controls.cancel.cancelled() => return Err(AppError::cancelled()),
        };
        let unproven = password.clone();
        let answering = databases::Answering::new(ui.sink.clone(), controls.input.clone(), d.kind, sudo, password);
        let proven = || {
            answering.settled();
            self.turned_down.lock().unwrap().remove(&account);
            if let (true, Some(p)) = (keep, &unproven) {
                match self.secrets.set(&account, p) {
                    Ok(()) => {
                        let _ = self.store.write(|db| {
                            db.databases.iter_mut().filter(|x| x.id == d.id).for_each(|x| x.has_saved_password = true);
                            Ok(())
                        });
                        self.platform.changed();
                    }
                    Err(e) => ui.sink.event(Event::Notice { message: format!("The password was not saved. {}", e.message) }),
                }
            }
        };
        let sink: Arc<dyn Sink> = answering.clone();
        // A password is right once the client says that it is ready, and not before.
        let settle = async {
            answering.given.notified().await;
            for _ in 0..300 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if answering.refused() {
                    // Some leave at this, and that is told as a failure. Others stay, as Redis does.
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    answering.settled();
                    self.turned_down.lock().unwrap().insert(account.clone());
                    ui.sink.event(Event::Notice { message: format!("{} did not accept the password. Close this tab and open the database again to enter another one.", d.kind.name()) });
                    break;
                }
                if answering.is_ready() {
                    proven();
                    break;
                }
            }
            std::future::pending::<()>().await
        };
        let plain = Advanced::default();
        let end = tokio::select! {
            end = shell::run(conn, channel, Start::Terminal(databases::open(&d)), &plain, controls, input, &sink, ready) => end?,
            () = settle => unreachable!("it never finishes"),
        };
        if answering.refused() {
            self.turned_down.lock().unwrap().insert(account);
            let who = if d.username.is_empty() { String::new() } else { format!(" for {}", d.username) };
            return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the password{who}.", d.kind.name())).hint("Reconnect to enter another one."));
        }
        if let End::Exited(status) = end {
            if let Some(e) = databases::missing(&d, &host.name, status) {
                return Err(e);
            }
            if answering.was_given() && status == Some(0) {
                proven();
            }
        }
        Ok(end)
    }

    /// The account of the password that sudo asks for: its own if there is one, or the login’s.
    fn sudo_secret(&self, host_id: &str, p: &Profile) -> String {
        if p.has_saved_sudo { sudo_account(host_id, &p.id) } else { password_account(host_id, &p.id) }
    }

    fn remember_address(&self, host_id: &str, profile: &Profile, info: &ConnectionInfo) {
        let Some(address) = info.address.as_ref().filter(|a| profile.last_address.as_ref() != Some(a)) else { return };
        let _ = self.store.write(|db| {
            let all = db.hosts.iter_mut().filter(|h| h.id == host_id).flat_map(|h| &mut h.profiles);
            all.filter(|p| p.id == profile.id && p.hostname == profile.hostname).for_each(|p| p.last_address = Some(address.clone()));
            Ok(())
        });
        self.platform.changed();
    }

    pub fn save_database(&self, mut d: SavedDatabase, password: Option<Secret>) -> Result<SavedDatabase> {
        databases::check(&mut d)?;
        let old = self.store.read(|db| db.databases.iter().find(|x| x.id == d.id).cloned());
        if !self.store.read(|db| db.hosts.iter().any(|h| h.id == d.host_id)) {
            return Err(AppError::not_found("host"));
        }
        if old.is_none() {
            d.id = new_id();
        }
        d.has_saved_password = old.is_some_and(|o| o.has_saved_password);
        let account = database_account(&d.id);
        // A password that is not used any more should not linger.
        match password.filter(|_| d.sign_in == DbSignIn::Password).or_else(|| (d.sign_in != DbSignIn::Password).then(|| secret(String::new()))) {
            Some(p) if p.is_empty() => {
                self.secrets.delete(&account)?;
                d.has_saved_password = false;
            }
            Some(p) => {
                self.secrets.set(&account, &p)?;
                d.has_saved_password = true;
                self.turned_down.lock().unwrap().remove(&account);
            }
            None => {}
        }
        self.store.write(|db| {
            match db.databases.iter_mut().find(|x| x.id == d.id) {
                Some(x) => *x = d.clone(),
                None => db.databases.push(d.clone()),
            }
            Ok(d)
        })
    }

    pub fn delete_database(&self, id: &str) -> Result<()> {
        self.store.write(|db| {
            db.databases.retain(|d| d.id != id);
            Ok(())
        })?;
        self.secrets.delete(&database_account(id))
    }

    /// A saved password, to look at or to paste elsewhere. The owner has to prove who they are
    /// each time, whatever the settings say.
    pub async fn reveal(&self, what: &SecretOf) -> Result<Secret> {
        let (account, of) = self.store.read(|db| {
            let host = |id: &str| db.hosts.iter().find(|h| h.id == id).ok_or_else(|| AppError::not_found("host"));
            Ok::<_, AppError>(match what {
                SecretOf::Login { host_id, profile_id } => (password_account(host_id, profile_id), host(host_id)?.name.clone()),
                SecretOf::Sudo { host_id, profile_id } => (sudo_account(host_id, profile_id), format!("sudo on {}", host(host_id)?.name)),
                SecretOf::User { host_id, profile_id, user } => (user_account(host_id, profile_id, user), format!("{user} on {}", host(host_id)?.name)),
                SecretOf::Database { id } => {
                    let d = db.databases.iter().find(|d| d.id == *id).ok_or_else(|| AppError::not_found("database"))?;
                    (database_account(id), format!("{} on {}", d.name, host(&d.host_id)?.name))
                }
            })
        })?;
        let _one = self.asking.lock().await;
        if !self.platform.prove_owner(&format!("show the password of {of}")).await {
            return Err(AppError::new(Code::NotAllowed, "You were not recognised, so the password stayed hidden."));
        }
        self.secrets.get(&account)?.ok_or_else(|| AppError::not_found("saved password"))
    }

    /// Keeps the name of another user, so that next time one click is enough.
    fn remember_user(&self, plan: &Plan, user: &str, via: Via, password: Option<Secret>, ui: &Ui) {
        let account = user_account(&plan.host.id, &plan.profile.id, user);
        let kept = password.is_some_and(|p| match self.secrets.set(&account, &p) {
            Ok(()) => true,
            Err(e) => {
                ui.sink.event(Event::Notice { message: format!("The password was not saved. {}", e.message) });
                false
            }
        });
        let _ = self.edit_host(&plan.host.id, |h| {
            let Some(p) = h.profiles.iter_mut().find(|p| p.id == plan.profile.id) else { return Ok(()) };
            match p.users.iter_mut().find(|u| u.name == user) {
                Some(u) => (u.via, u.has_saved_password) = (via, u.has_saved_password || kept),
                None => p.users.push(OtherUser { name: user.into(), via, has_saved_password: kept }),
            }
            Ok(())
        });
        self.platform.changed();
    }

    pub fn forget_user(&self, host_id: &str, profile_id: &str, user: &str) -> Result<()> {
        self.edit_host(host_id, |h| {
            if let Some(p) = h.profiles.iter_mut().find(|p| p.id == profile_id) {
                p.users.retain(|u| u.name != user);
            }
            Ok(())
        })?;
        self.secrets.delete(&user_account(host_id, profile_id, user))
    }

    /// The way to a server that does not speak SSH, through its jump hosts if it has any.
    async fn way(self: &Arc<Self>, hops: &[Hop], ui: &Ui) -> Result<Way> {
        self.allow_programs(hops).await?;
        Way::open(hops, &self.known, ui, &self.auth_context()).await
    }

    /// Signs in to a server that has only FTP, and says where the home folder is.
    async fn sign_in(self: &Arc<Self>, (host, p): (&Host, &Profile), hops: &[Hop], given: Option<Secret>, can_save: bool, ui: &Ui) -> Result<(Arc<ftp::Ftp>, String, ConnectionInfo)> {
        let site = Site {
            label: host.name.clone(),
            hostname: p.hostname.clone(),
            port: p.port,
            timeout: Duration::from_secs(p.advanced.connect_timeout_secs.into()),
            keepalive: (p.advanced.keepalive_secs > 0).then(|| Duration::from_secs(p.advanced.keepalive_secs.into())),
            encryption: p.encryption,
            username: p.username.clone(),
        };
        let mut login = Login { core: self, host, profile: p, ui, given: given.filter(|g| !g.is_empty()), can_save, fresh: true, asked: 0, keep: None };
        let way = self.way(hops, ui).await?;
        let r = ftp::open(way, site, Arc::new(Certificates(Arc::downgrade(self))), ui, &mut login).await?;
        if let Some(p2) = login.keep.take() {
            // Now it is known to be right.
            match self.secrets.set(&password_account(&host.id, &p.id), &p2) {
                Ok(()) => Flags(Arc::downgrade(self)).password_saved(&host.id, &p.id),
                Err(e) => ui.sink.event(Event::Notice { message: format!("The password was not saved. {}", e.message) }),
            }
        }
        Ok(r)
    }

    /// A terminal over something other than SSH, or files over FTP.
    async fn serve_plain(
        self: &Arc<Self>,
        plan: &Plan,
        controls: &Arc<Controls>,
        input: mpsc::Receiver<Input>,
        sink: &Arc<dyn Sink>,
        ready: impl FnOnce(&ConnectionInfo),
    ) -> Result<End> {
        let ui = Ui::new(sink.clone(), self.prompts.clone(), controls.cancel.clone());
        let p = &plan.profile;
        let info = ConnectionInfo { hops: plan.hops.len() + 1, ..Default::default() };
        if p.protocol == Protocol::Ftp {
            let (ftp, home, info) = tokio::select! {
                r = self.sign_in((&plan.host, p), &plan.hops, None, true, &ui) => r?,
                () = controls.cancel.cancelled() => return Err(AppError::cancelled()),
            };
            let end = files::run_ftp(&ftp, home, (&plan.host.id, &plan.host.name), &controls.files, &controls.cancel, sink, || ready(&info)).await;
            ftp.close().await;
            return end;
        }
        if p.protocol == Protocol::Serial {
            reach::stages(&ui, &plan.host.name, 1)(Stage::Connecting);
            let (path, line) = (p.hostname.clone(), p.line.clone());
            let port = tokio::task::spawn_blocking(move || serial::open(&path, &line)).await.map_err(|e| AppError::new(Code::Internal, e.to_string()))??;
            return serial::run(port, controls, input, sink, || ready(&info)).await;
        }
        let (way, (stream, address)) = tokio::select! {
            r = async {
                let way = self.way(&plan.hops, &ui).await?;
                let to = way.to(&place(&plan.host, p), reach::stages(&ui, &plan.host.name, way.hops())).await?;
                Ok::<_, AppError>((way, to))
            } => r?,
            () = controls.cancel.cancelled() => return Err(AppError::cancelled()),
        };
        let info = ConnectionInfo { address: address.map(|a| a.to_string()), ..info };
        let size = *controls.size.lock().unwrap();
        let end = telnet::run(stream, Telnet::new(&p.advanced.term, &p.username, size), controls, input, sink, || ready(&info)).await;
        way.close().await;
        end
    }

    /// Adds the key, signs in with it and nothing else, and only then relies on it.
    async fn install(self: &Arc<Self>, plan: &Plan, conn: &Arc<Connection>, key_id: &str, replaces: Option<&str>, ui: &Ui) -> Result<()> {
        let line = |id: &str| self.key(id).and_then(|k| keys::public_key(&k)).and_then(|p| keys::public_line(&p));
        let new = line(key_id)?;
        let old = replaces.map(line).transpose()?;
        let added = install::add(conn, &new).await?;
        let (host, profile) = self.choose(&plan.host.id, Some(&plan.profile.id), Some(key_id.to_string()))?;
        let mut hops = self.route(&host, &profile, None)?;
        if let Some(target) = hops.last_mut() {
            target.only_key = true;
        }
        match connect::connect(&hops, &self.known, ui, &self.auth_context()).await {
            Ok(c) => c.close().await,
            Err(e) if e.code == Code::AuthFailed => {
                return Err(AppError::new(Code::AuthFailed, "The key is on the server, but signing in with it did not work. Nothing else was changed.")
                    .hint("The server may keep keys somewhere else, or not allow this kind of key."));
            }
            Err(e) => return Err(e),
        }
        self.edit_host(&host.id, |h| {
            let p = h.profiles.iter_mut().find(|p| p.id == profile.id).ok_or_else(|| AppError::not_found("profile"))?;
            (p.auth, p.key_id, h.updated_at) = (AuthMethod::Key, Some(key_id.to_string()), now_ms());
            Ok(())
        })?;
        let removed = match &old {
            Some(old) => install::remove(conn, old, &new).await?,
            None => 0,
        };
        ui.sink.event(Event::Installed { added, removed });
        self.platform.changed();
        Ok(())
    }

    /// Who can sign in to this account with a key. It is remembered, to be seen without connecting.
    async fn access(self: &Arc<Self>, plan: &Plan, conn: &Arc<Connection>, remove: Option<&str>, restore: Option<&str>, ui: &Ui) -> Result<()> {
        let mut now = access::list(conn).await?;
        if let Some(print) = remove {
            let own = |k: &KeyRecord| k.fingerprint.as_deref() == Some(print) && plan.host.profiles.iter().any(|p| p.auth == AuthMethod::Key && p.key_id.as_ref() == Some(&k.id));
            if self.store.read(|db| db.keys.iter().any(own)) {
                return Err(AppError::invalid(format!("{} is set to sign in with this key, so it stays.", plan.host.name)).hint("Choose another key for this host first."));
            }
            access::take(conn, &now, print).await?;
        }
        if let Some(line) = restore {
            access::give(conn, line).await?;
        }
        if remove.is_some() || restore.is_some() {
            now = access::list(conn).await?;
        }
        (now.host_id, now.profile_id) = (plan.host.id.clone(), plan.profile.id.clone());
        self.store.write(|db| {
            db.access.retain(|a| (&a.host_id, &a.profile_id) != (&now.host_id, &now.profile_id));
            db.access.push(now.clone());
            Ok(())
        })?;
        ui.sink.event(Event::Access { access: now });
        self.platform.changed();
        Ok(())
    }

    fn forward(&self, id: &str) -> Result<Forward> {
        self.store.read(|db| db.forwards.iter().find(|f| f.id == id).cloned()).ok_or_else(|| AppError::not_found("port forward"))
    }

    /// The connection of an open session, to run something else on it.
    pub fn connection(&self, session: &str) -> Result<Arc<Connection>> {
        self.controls(session).and_then(|c| c.link.lock().unwrap().upgrade()).ok_or_else(|| AppError::not_found("session"))
    }

    pub fn session_files(&self, session: &str) -> Result<Arc<Files>> {
        self.controls(session)
            .and_then(|c| c.files.lock().unwrap().clone())
            .ok_or_else(|| AppError::new(Code::ConnectionLost, "This file browser is no longer connected."))
    }

    /// Some folders on this computer hold passwords, or decide what programs do. The user agrees in
    /// a system dialog before anything is read from there for a server, or changed there.
    pub async fn agree_private(&self, paths: impl IntoIterator<Item = &str>, doing: Touch<'_>) -> Result<()> {
        let Some(place) = paths.into_iter().find_map(|p| private_place(&self.paths.home, &here::native(p).ok()?)) else { return Ok(()) };
        let (title, message, yes) = match doing {
            Touch::Send(to) => (format!("Send files from {place} to {to}?"), "This part of your computer often holds passwords and sign-ins. Private keys are left out in any case.", "Send"),
            Touch::Receive(from) => (format!("Put files from {from} into {place}?"), "Programs on your computer read their settings here, so what arrives could change what they do.", "Copy"),
            Touch::Change => (format!("Change files in {place}?"), "Programs on your computer keep their settings here, and may stop working without them.", "Change"),
        };
        let _one = self.asking.lock().await;
        if self.platform.confirm(&title, message, yes).await { Ok(()) } else { Err(AppError::cancelled()) }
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
        let mut hops = self.route(&host, &profile, req.password.clone())?;
        if let Some(target) = hops.last_mut()
            && !has_saved && profile.protocol == Protocol::Ssh {
                // Offering to remember a password makes no sense before the host exists.
                target.saved_as = None;
            }
        let (controls, _input) = self.register(&req.session_id, 80, 24)?;
        let ui = Ui::new(sink, self.prompts.clone(), controls.cancel.clone());
        let result = tokio::select! {
            r = self.try_out(&host, &profile, &hops, req.password, &ui) => r,
            () = controls.cancel.cancelled() => Err(AppError::cancelled()),
        };
        self.sessions.lock().unwrap().remove(&req.session_id);
        result
    }

    async fn try_out(self: &Arc<Self>, host: &Host, profile: &Profile, hops: &[Hop], password: Option<Secret>, ui: &Ui) -> Result<ConnectionInfo> {
        if profile.protocol == Protocol::Ssh {
            self.allow_programs(hops).await?;
            let conn = connect::connect(hops, &self.known, ui, &self.auth_context()).await?;
            let info = conn.info.clone();
            conn.close().await;
            return Ok(info);
        }
        if profile.protocol == Protocol::Ftp {
            let (ftp, _, info) = self.sign_in((host, profile), hops, password, profile.has_saved_password, ui).await?;
            ftp.close().await;
            return Ok(info);
        }
        if profile.protocol == Protocol::Serial {
            serial::open(&profile.hostname, &profile.line)?;
        } else {
            let way = self.way(hops, ui).await?;
            let there = way.to(&place(host, profile), reach::stages(ui, &host.name, way.hops())).await;
            way.close().await;
            there?;
        }
        Ok(ConnectionInfo { hops: hops.len() + 1, ..Default::default() })
    }

    fn controls(&self, id: &str) -> Option<Arc<Controls>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    pub async fn write(&self, id: &str, data: Bytes) -> Result<()> {
        let c = self.controls(id).ok_or_else(|| AppError::not_found("session"))?;
        c.input.send(Input::Data(data)).await.map_err(|_| AppError::not_found("session"))
    }

    /// The next connection to this server asks about its certificate again.
    pub fn forget_certificate(&self, host: &str, port: u16) -> Result<()> {
        self.store.write(|db| {
            db.certificates.retain(|c| !c.is_for(host, port));
            Ok(())
        })
    }

    /// Makes sure the owner is here before a saved password is used, if that is switched on.
    pub async fn unlock_passwords(&self) -> Result<()> {
        if self.store.read(|db| db.settings.touch_id) { self.prove_owner().await } else { Ok(()) }
    }

    /// Answers a password prompt in a terminal, as sudo shows. The UI says when, but never gets to
    /// see a saved password. One that was `typed` is kept only after `keep_password`.
    pub async fn enter_password(&self, id: &str, typed: Option<Secret>) -> Result<()> {
        let c = self.controls(id).ok_or_else(|| AppError::not_found("session"))?;
        let (host, profile) = c.account.lock().unwrap().clone().ok_or_else(|| AppError::not_found("saved password"))?;
        let password = match typed {
            // Anything else would press keys of its own.
            Some(p) if p.is_empty() || p.chars().any(char::is_control) => return Err(AppError::invalid("That cannot be typed as a password.")),
            Some(p) => {
                *c.unproven.lock().unwrap() = Some(p.clone());
                p
            }
            None => {
                let own = self.store.read(|db| db.hosts.iter().find(|h| h.id == host).and_then(|h| h.profile(Some(&profile))).map(|p| self.sudo_secret(&host, p)));
                self.saved_secret(&own.unwrap_or_default()).await?.ok_or_else(|| AppError::not_found("saved password"))?
            }
        };
        let line = [password.as_bytes(), b"\r"].concat();
        c.input.send(Input::Secret(line.into())).await.map_err(|_| AppError::not_found("session"))
    }

    /// Saves the password that was just typed, or forgets it because the server refused it.
    pub fn keep_password(self: &Arc<Self>, id: &str, keep: bool) -> Result<()> {
        let Some(c) = self.controls(id) else { return Ok(()) };
        let (password, account) = (c.unproven.lock().unwrap().take(), c.account.lock().unwrap().clone());
        if let (true, Some(p), Some((host, profile))) = (keep, password, account) {
            // The one for signing in stays as it is if sudo wants another.
            let apart = self.store.read(|db| db.hosts.iter().find(|h| h.id == host).and_then(|h| h.profile(Some(&profile))).is_some_and(|x| x.has_saved_sudo || (x.has_saved_password && x.auth == AuthMethod::Password)));
            if !apart {
                self.secrets.set(&password_account(&host, &profile), &p)?;
                Flags(Arc::downgrade(self)).password_saved(&host, &profile);
                return Ok(());
            }
            self.secrets.set(&sudo_account(&host, &profile), &p)?;
            self.edit_host(&host, |h| {
                h.profiles.iter_mut().filter(|x| x.id == profile).for_each(|x| x.has_saved_sudo = true);
                Ok(())
            })?;
            self.platform.changed();
        }
        Ok(())
    }

    /// Sends the long pause that a router or boot loader listens for.
    pub async fn send_break(&self, id: &str) -> Result<()> {
        let c = self.controls(id).ok_or_else(|| AppError::not_found("session"))?;
        c.input.send(Input::Break).await.map_err(|_| AppError::not_found("session"))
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
    // One without a profile means the first that can be passed through.
    let ssh = |p: &&Profile| p.protocol == Protocol::Ssh;
    let p = h.profile(profile_id).or_else(|| h.profile(None)).filter(ssh).or_else(|| h.profiles.iter().find(ssh));
    Ok((h, p.ok_or_else(|| AppError::invalid(format!("\u{201c}{}\u{201d} cannot be a jump host, because it does not use SSH.", h.name)))?))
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
                proxy_command: None,
                only_key: false,
            }),
        }
    }
    if out.len() > 16 {
        return Err(AppError::invalid("This connection passes through too many machines."));
    }
    // Only the machines on the way speak SSH. The last step is made by something else.
    if p.protocol != Protocol::Ssh {
        trail.pop();
        return Ok(());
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
        proxy_command: Some(p.proxy_command.clone()).filter(|c| !c.is_empty()),
        only_key: false,
    });
    trail.pop();
    Ok(())
}

pub(crate) fn only_ssh(p: &Profile, what: &str) -> Result<()> {
    if p.protocol == Protocol::Ssh {
        return Ok(());
    }
    Err(AppError::invalid(format!("{what} needs SSH, and this connection uses {}.", p.protocol.name())))
}

fn place<'a>(h: &'a Host, p: &'a Profile) -> Place<'a> {
    Place {
        label: &h.name,
        hostname: &p.hostname,
        port: p.port,
        timeout: Duration::from_secs(p.advanced.connect_timeout_secs.into()),
        keepalive: (p.advanced.keepalive_secs > 0).then(|| Duration::from_secs(p.advanced.keepalive_secs.into())),
    }
}

/// Finds the password that `su` or `sudo` asks for: the saved one first, then the user is asked.
struct Passwords<'a> {
    core: &'a Arc<Core>,
    plan: &'a Plan,
    ui: &'a Ui,
    user: &'a str,
    via: Via,
    /// The saved one has not been tried yet.
    fresh: bool,
    asked: usize,
    /// To be saved if it turns out to be right.
    keep: Option<Secret>,
}

impl switch::Passwords for Passwords<'_> {
    async fn next(&mut self, trouble: Option<String>) -> Result<Secret> {
        let (host, profile) = (&self.plan.host, &self.plan.profile);
        let (account, saved, who) = match self.via {
            Via::Su => (user_account(&host.id, &profile.id, self.user), profile.users.iter().any(|u| u.name == self.user && u.has_saved_password), self.user),
            // sudo wants the password of the one who asks.
            Via::Sudo => (self.core.sudo_secret(&host.id, profile), profile.has_saved_sudo || profile.has_saved_password, profile.username.as_str()),
        };
        let mut reason = trouble.map(|t| if self.asked == 0 { "The saved password was not accepted.".into() } else { t });
        if std::mem::take(&mut self.fresh) && saved {
            match self.core.saved_secret(&account).await {
                Ok(Some(p)) => return Ok(p),
                Ok(None) => {}
                Err(e) => reason = Some(e.message),
            }
        }
        if self.asked == 3 {
            return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the password for {who}.", host.name)));
        }
        self.asked += 1;
        let reason = reason.or_else(|| Some(match self.via {
            Via::Su => format!("To show the files of {}, su asks for that user\u{2019}s password.", self.user),
            Via::Sudo => format!("To show the files of {}, sudo asks for your own password on this server.", self.user),
        }));
        // A login password is saved where it is used to sign in, not here.
        let q = Question::Password { username: who.into(), host: host.name.clone(), reason, can_save: self.via == Via::Su };
        match self.ui.ask(q).await? {
            Answer::Secret { value, remember } => {
                self.keep = (remember && self.via == Via::Su).then(|| value.clone());
                Ok(value)
            }
            _ => Err(AppError::cancelled()),
        }
    }
}

/// Finds the password for a server that does not speak SSH: the saved one first, then the user is
/// asked.
struct Login<'a> {
    core: &'a Arc<Core>,
    host: &'a Host,
    profile: &'a Profile,
    ui: &'a Ui,
    /// Typed in already, while the host was being set up.
    given: Option<Secret>,
    can_save: bool,
    /// The saved one has not been tried yet.
    fresh: bool,
    asked: usize,
    /// To be saved if it turns out to be right.
    keep: Option<Secret>,
}

impl switch::Passwords for Login<'_> {
    async fn next(&mut self, trouble: Option<String>) -> Result<Secret> {
        if let Some(p) = self.given.take() {
            return Ok(p);
        }
        let (host, profile) = (self.host, self.profile);
        let mut reason = trouble;
        if std::mem::take(&mut self.fresh) && profile.has_saved_password {
            match self.core.saved_secret(&password_account(&host.id, &profile.id)).await {
                Ok(Some(p)) => return Ok(p),
                Ok(None) => {}
                Err(e) => reason = Some(e.message),
            }
        } else if reason.is_some() && self.asked == 0 && profile.has_saved_password {
            reason = Some("The saved password was not accepted.".into());
        }
        if self.asked == 3 {
            return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the password for {}.", host.name, profile.username)));
        }
        self.asked += 1;
        let reason = reason.or_else(|| (profile.encryption == Encryption::Off).then(|| "It is sent without encryption, so others on the network can read it.".into()));
        match self.ui.ask(Question::Password { username: profile.username.clone(), host: host.name.clone(), reason, can_save: self.can_save }).await? {
            Answer::Secret { value, remember } => {
                self.keep = (remember && self.can_save).then(|| value.clone());
                Ok(value)
            }
            _ => Err(AppError::cancelled()),
        }
    }
}

/// Which saved password.
#[derive(Deserialize)]
#[serde(tag = "of", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SecretOf {
    Login { host_id: String, profile_id: String },
    Sudo { host_id: String, profile_id: String },
    User { host_id: String, profile_id: String, user: String },
    Database { id: String },
}

/// What is about to happen to files in a private place on this computer.
pub enum Touch<'a> {
    Send(&'a str),
    Receive(&'a str),
    Change,
}

/// Whether a path is in a part of the home folder that is not for documents, and what to call it.
fn private_place(home: &Path, path: &Path) -> Option<String> {
    // The folder decides, with links worked out. The name itself may not be there yet.
    let real = |p: &Path| p.canonicalize().ok();
    let home = real(home)?;
    let full = real(path).or_else(|| Some(real(path.parent()?)?.join(path.file_name()?)))?;
    if home == full {
        return Some("your home folder".into());
    }
    if home.starts_with(&full) {
        // Without the marks that Windows puts before a path that was looked up.
        let plain = here::shown(&full).ok().and_then(|p| here::native(&p).ok());
        return Some(plain.unwrap_or(full).display().to_string());
    }
    private_part(&home, &full)
}

#[cfg(not(windows))]
fn private_part(home: &Path, full: &Path) -> Option<String> {
    let first = match full.strip_prefix(home) {
        // iCloud Drive and its like live in the Library, and hold documents.
        Ok(rest) if rest.starts_with("Library/Mobile Documents") || rest.starts_with("Library/CloudStorage") => return None,
        Ok(rest) => rest.components().next()?.as_os_str().to_string_lossy().into_owned(),
        // Outside of it, only programs that start by themselves matter.
        Err(_) => return full.starts_with("/Library").then(|| "/Library".into()),
    };
    (first.starts_with('.') || first == "Library").then(|| format!("~/{first}"))
}

#[cfg(windows)]
fn private_part(home: &Path, full: &Path) -> Option<String> {
    let Ok(rest) = full.strip_prefix(home) else {
        // Programs that start by themselves are kept here for everyone.
        let shared = std::env::var_os("ProgramData").map_or_else(|| r"C:\ProgramData".into(), PathBuf::from).canonicalize().ok()?;
        return full.starts_with(shared).then(|| "ProgramData".into());
    };
    // PowerShell runs what is in its folder each time it starts, and that is among the documents.
    let shell = |c: std::path::Component| ["PowerShell", "WindowsPowerShell"].iter().any(|n| c.as_os_str().eq_ignore_ascii_case(n));
    if rest.components().any(shell) {
        return Some("the folder of PowerShell".into());
    }
    let first = rest.components().next()?.as_os_str().to_string_lossy();
    (first.starts_with('.') || first.eq_ignore_ascii_case("AppData")).then(|| format!(r"~\{first}"))
}

/// Hangs up if nobody else is using the connection.
async fn release(conn: Arc<Connection>) {
    if let Some(last) = Arc::into_inner(conn) {
        last.close().await;
    }
}

/// The first terminal on a host always gets the same name, so it finds its session again.
fn tmux_name(slot: u16) -> String {
    if slot < 2 { "patchbay".into() } else { format!("patchbay-{slot}") }
}

/// Wipes the plain copy once it has been handed on.
pub fn secret(s: String) -> Secret {
    Zeroizing::new(s)
}
