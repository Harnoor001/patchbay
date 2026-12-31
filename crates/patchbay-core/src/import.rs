//! Turning `~/.ssh/config` entries into hosts, and keeping up with later changes to the file.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::core::Core;
use crate::error::Result;
use crate::files::same_path;
use crate::model::*;
use crate::ssh_config::{ConfigEntry, Reader, parse_destination};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryState {
    New,
    Imported,
    /// Edited in the file since it was imported.
    Changed,
    Ignored,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigItem {
    #[serde(flatten)]
    pub entry: ConfigEntry,
    pub state: EntryState,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigStatus {
    pub path: String,
    pub exists: bool,
    pub items: Vec<ConfigItem>,
    pub problems: Vec<String>,
}

impl Core {
    fn config_path(&self) -> PathBuf {
        self.paths.ssh_dir.join("config")
    }

    pub fn config_entries(&self) -> (Vec<ConfigEntry>, Vec<String>) {
        let user = whoami::username();
        Reader { home: &self.paths.home, ssh_dir: &self.paths.ssh_dir, local_user: &user }.read(&self.config_path())
    }

    pub fn config_status(&self) -> ConfigStatus {
        let (entries, problems) = self.config_entries();
        let items = self.store.read(|db| {
            entries
                .into_iter()
                .map(|entry| {
                    let origin = db.hosts.iter().filter_map(|h| h.config_origin.as_ref()).find(|o| o.alias == entry.alias);
                    let state = match origin {
                        Some(o) if o.signature == entry.signature() => EntryState::Imported,
                        Some(_) => EntryState::Changed,
                        None if db.ignored_aliases.contains(&entry.alias) => EntryState::Ignored,
                        None => EntryState::New,
                    };
                    ConfigItem { entry, state }
                })
                .collect()
        });
        let path = self.config_path();
        ConfigStatus { exists: path.is_file(), path: path.display().to_string(), items, problems }
    }

    /// On the very first launch, brings in every host from the config file.
    pub fn first_import(&self) -> Result<usize> {
        if self.store.read(|db| db.first_import_done) {
            return Ok(0);
        }
        self.rescan_keys()?;
        let all: Vec<String> = self.config_entries().0.into_iter().map(|e| e.alias).collect();
        let n = self.import_config(&all)?;
        self.store.write(|db| {
            db.first_import_done = true;
            Ok(())
        })?;
        Ok(n)
    }

    pub fn ignore_config(&self, aliases: &[String]) -> Result<()> {
        self.store.write(|db| {
            for a in aliases {
                if !db.ignored_aliases.contains(a) {
                    db.ignored_aliases.push(a.clone());
                }
            }
            Ok(())
        })
    }

    /// Adds the named entries as hosts, or updates the ones already imported. Names,
    /// descriptions, tags and extra profiles the user added are kept.
    pub fn import_config(&self, aliases: &[String]) -> Result<usize> {
        self.rescan_keys()?;
        let entries: Vec<ConfigEntry> = self.config_entries().0.into_iter().filter(|e| aliases.contains(&e.alias)).collect();
        self.store.write(|db| {
            // First give every entry a host, so jump hosts can point at each other in any order.
            for e in &entries {
                db.ignored_aliases.retain(|a| *a != e.alias);
                if !db.hosts.iter().any(|h| h.config_origin.as_ref().is_some_and(|o| o.alias == e.alias)) {
                    db.hosts.push(new_host(e));
                }
            }
            for e in &entries {
                let (auth, key_id) = sign_in(db, e);
                let jumps = e.proxy_jump.iter().filter_map(|j| jump(db, e, j)).collect();
                let Some(h) = db.hosts.iter_mut().find(|h| h.config_origin.as_ref().is_some_and(|o| o.alias == e.alias)) else { continue };
                let Some(o) = h.config_origin.as_mut() else { continue };
                o.signature = e.signature();
                let id = o.profile_id.clone();
                let i = h.profiles.iter().position(|p| p.id == id).unwrap_or(0);
                let p = &mut h.profiles[i];
                p.hostname = e.hostname.clone();
                p.port = e.port;
                p.username = e.username.clone();
                p.auth = auth;
                p.key_id = key_id;
                p.jumps = jumps;
                if let Some(s) = e.connect_timeout_secs {
                    p.advanced.connect_timeout_secs = s.clamp(3, 120);
                }
                if let Some(s) = e.keepalive_secs {
                    p.advanced.keepalive_secs = s.min(3600);
                }
                if let Some(c) = &e.remote_command {
                    p.advanced.startup_command = c.clone();
                }
                p.proxy_command = e.proxy_command.clone().unwrap_or_default();
                p.advanced.forward_agent = e.forward_agent;
                p.advanced.forward_x11 = e.forward_x11;
                p.advanced.env = e.env.iter().map(|(name, value)| EnvVar { name: name.clone(), value: value.clone() }).collect();
                h.updated_at = now_ms();
                let host_id = h.id.clone();
                // A forward that is still in the file keeps its id and name.
                let (kept, others): (Vec<_>, Vec<_>) = std::mem::take(&mut db.forwards).into_iter().partition(|f| f.from_config && f.host_id == host_id);
                db.forwards = others;
                for c in &e.forwards {
                    let old = kept.iter().find(|f| (f.kind, f.listen_port) == (c.kind, c.listen_port));
                    db.forwards.push(Forward {
                        id: old.map_or_else(new_id, |f| f.id.clone()),
                        name: old.map(|f| f.name.clone()).unwrap_or_default(),
                        host_id: host_id.clone(),
                        kind: c.kind,
                        listen_port: c.listen_port,
                        target_host: c.target_host.clone(),
                        target_port: c.target_port,
                        from_config: true,
                    });
                }
            }
            Ok(entries.len())
        })
    }
}

fn new_host(e: &ConfigEntry) -> Host {
    let profile = Profile {
        id: new_id(),
        name: if e.proxy_jump.is_empty() { "Direct" } else { "Through jump host" }.into(),
        protocol: Protocol::Ssh,
        hostname: e.hostname.clone(),
        port: e.port,
        username: e.username.clone(),
        auth: AuthMethod::Agent,
        key_id: None,
        jumps: vec![],
        proxy_command: String::new(),
        advanced: Advanced::default(),
        line: Line::default(),
        encryption: Default::default(),
        has_saved_password: false,
        has_saved_sudo: false,
        last_address: None,
        users: vec![],
    };
    Host {
        id: new_id(),
        name: e.alias.clone(),
        description: String::new(),
        notes: String::new(),
        tags: vec![],
        workspace_id: None,
        pinned: false,
        default_profile_id: profile.id.clone(),
        config_origin: Some(ConfigOrigin { alias: e.alias.clone(), signature: String::new(), profile_id: profile.id.clone() }),
        profiles: vec![profile],
        created_at: now_ms(),
        updated_at: now_ms(),
        last_connected_at: None,
        last_result: None,
    }
}

/// The same choice `ssh` would make: the listed key, or the usual default key, or the agent.
fn sign_in(db: &mut Database, e: &ConfigEntry) -> (AuthMethod, Option<String>) {
    if e.password_only {
        return (AuthMethod::Password, None);
    }
    let find = |p: &Path| {
        let is = |saved: &Option<String>| saved.as_ref().is_some_and(|s| same_path(Path::new(s), p));
        db.keys.iter().find(|k| is(&k.private_path) || is(&k.public_path)).map(|k| k.id.clone())
    };
    let found = e.identity_files.iter().find_map(|p| find(p));
    if found.is_some() {
        return (AuthMethod::Key, found);
    }
    if let Some(p) = e.identity_files.first() {
        // Keep the link even though the file is missing, so the user is told instead of left guessing.
        let path = p.display().to_string();
        let k = KeyRecord {
            id: new_id(),
            name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone()),
            private_path: Some(path),
            cord: crate::keys::next_cord(&db.keys),
            added_at: now_ms(),
            ..Default::default()
        };
        let id = k.id.clone();
        db.keys.push(k);
        return (AuthMethod::Key, Some(id));
    }
    let usual = ["id_ed25519", "id_ecdsa", "id_rsa"].iter().find_map(|n| {
        db.keys.iter().find(|k| k.private_path.as_deref().is_some_and(|p| Path::new(p).ends_with(Path::new(".ssh").join(n)))).map(|k| k.id.clone())
    });
    match usual {
        Some(id) => (AuthMethod::Key, Some(id)),
        None => (AuthMethod::Agent, None),
    }
}

fn jump(db: &Database, own: &ConfigEntry, written: &str) -> Option<Jump> {
    let by_alias = |name: &str| {
        db.hosts.iter().find(|h| h.config_origin.as_ref().is_some_and(|o| o.alias == name && o.alias != own.alias)).map(|h| h.id.clone())
    };
    if let Some(host_id) = by_alias(written) {
        return Some(Jump::Host { host_id, profile_id: None });
    }
    let (username, hostname, port) = parse_destination(written)?;
    Some(Jump::Address { hostname, port, username })
}
