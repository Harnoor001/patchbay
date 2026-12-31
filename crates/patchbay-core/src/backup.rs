//! A copy of everything Patchbay knows, locked with a passphrase.
//!
//! Private keys are never in it. Saved passwords are, only if asked for. The passphrase goes
//! through Argon2id and the contents through XChaCha20-Poly1305, which also shows any change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::core::Core;
use crate::error::{AppError, Code, Result};
use crate::files;
use crate::keys;
use crate::model::*;
use crate::secrets::{Secret, database_account, passphrase_account, password_account, profile_accounts, sudo_account, user_account};
use crate::databases;
use crate::validate;

const MAGIC: &[u8; 18] = b"PATCHBAY-BACKUP-1\n";
const SALT: usize = 16;
const NONCE: usize = 24;
const MAX_FILE: u64 = 64 * 1024 * 1024;
pub const MIN_PASSPHRASE: usize = 10;

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Contents {
    hosts: Vec<Host>,
    keys: Vec<KeyRecord>,
    workspaces: Vec<Workspace>,
    settings: Settings,
    forwards: Vec<Forward>,
    commands: Vec<SavedCommand>,
    databases: Vec<SavedDatabase>,
    /// Keychain account to secret. Empty unless passwords were included.
    secrets: HashMap<String, Secret>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    pub hosts: usize,
    /// Already here, and left as they are.
    pub kept: usize,
    pub commands: usize,
    pub passwords: usize,
    /// Keys the hosts use whose files are not on this computer.
    pub missing_keys: Vec<String>,
}

fn cipher(passphrase: &str, salt: &[u8]) -> Result<XChaCha20Poly1305> {
    let broken = |_| AppError::new(Code::Internal, "The backup could not be locked.");
    // 64 MiB and three passes: about a quarter of a second here, and dear to guess at.
    let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(broken)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(passphrase.as_bytes(), salt, &mut *key).map_err(broken)?;
    XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| AppError::new(Code::Internal, "The backup could not be locked."))
}

fn seal(plain: &[u8], passphrase: &str) -> Result<Vec<u8>> {
    // Version 4 UUIDs come from the system's secure random source: 122 random bits each.
    let random: Vec<u8> = (0..3).flat_map(|_| *uuid::Uuid::new_v4().as_bytes()).collect();
    let (salt, nonce) = (&random[..SALT], &random[SALT..SALT + NONCE]);
    let mut out = [&MAGIC[..], salt, nonce].concat();
    let nonce = XNonce::try_from(nonce).expect("the length is fixed");
    let sealed = cipher(passphrase, salt)?.encrypt(&nonce, Payload { msg: plain, aad: &out }).map_err(|_| AppError::new(Code::Internal, "The backup could not be locked."))?;
    out.extend(sealed);
    Ok(out)
}

fn open(file: &[u8], passphrase: &str) -> Result<Zeroizing<Vec<u8>>> {
    const HEAD: usize = MAGIC.len() + SALT + NONCE;
    if file.len() < HEAD || !file.starts_with(MAGIC) {
        return Err(AppError::invalid("That is not a Patchbay backup, or it was made by a newer version."));
    }
    let (head, body) = file.split_at(HEAD);
    let (salt, nonce) = head[MAGIC.len()..].split_at(SALT);
    let nonce = XNonce::try_from(nonce).expect("the length is fixed");
    cipher(passphrase, salt)?
        .decrypt(&nonce, Payload { msg: body, aad: head })
        .map(Zeroizing::new)
        .map_err(|_| AppError::new(Code::KeyEncrypted, "That passphrase does not open this backup.").hint("If you are sure of it, the file may be damaged."))
}

/// Paths in the home folder are kept as `~/…`, so they fit another computer.
fn swap_home(k: &mut KeyRecord, f: impl Fn(&str) -> String) {
    for p in [&mut k.private_path, &mut k.public_path].into_iter().flatten() {
        *p = f(p);
    }
}

/// A path as the backup has it: the home folder is `~`, and slashes lean one way, so that it means
/// the same on a Mac and on Windows.
fn from_home(path: &str, home: &str) -> String {
    let rest = path.strip_prefix(home).filter(|r| r.starts_with(std::path::is_separator));
    rest.map_or_else(|| path.to_string(), |r| format!("~{}", r.replace(std::path::MAIN_SEPARATOR, "/")))
}

/// The same path on this computer.
fn to_home(path: &str, home: &str) -> String {
    path.strip_prefix("~/").map_or_else(|| path.to_string(), |r| Path::new(home).join(r.replace('/', std::path::MAIN_SEPARATOR_STR)).display().to_string())
}

impl Core {
    pub async fn make_backup(&self, passphrase: Secret, with_passwords: bool) -> Result<Option<PathBuf>> {
        if passphrase.chars().count() < MIN_PASSPHRASE {
            return Err(AppError::invalid(format!("Use at least {MIN_PASSPHRASE} characters. Anyone with the file can try to guess it.")));
        }
        if with_passwords {
            self.prove_owner().await?;
        }
        let home = self.paths.home.display().to_string();
        let mut c = self.store.read(|db| Contents {
            hosts: db.hosts.clone(),
            keys: db.keys.clone(),
            workspaces: db.workspaces.clone(),
            settings: db.settings.clone(),
            forwards: db.forwards.clone(),
            commands: db.commands.clone(),
            databases: db.databases.clone(),
            secrets: HashMap::new(),
        });
        if with_passwords {
            let hosts = c.hosts.iter().flat_map(|h| h.profiles.iter().flat_map(|p| profile_accounts(&h.id, p)));
            let accounts: Vec<String> = hosts.chain(c.keys.iter().filter(|k| k.has_saved_passphrase).map(|k| passphrase_account(&k.id)))
                .chain(c.databases.iter().filter(|d| d.has_saved_password).map(|d| database_account(&d.id)))
                .collect();
            for a in accounts {
                if let Some(s) = self.secrets.get(&a)? {
                    c.secrets.insert(a, s);
                }
            }
        }
        for k in &mut c.keys {
            swap_home(k, |p| from_home(p, &home));
        }
        let Some(path) = self.platform.save_file("Save backup", "Patchbay backup.patchbay").await else { return Ok(None) };
        if matches!(keys::inspect_private(&path), Ok(Some(_))) {
            return Err(AppError::new(Code::FileExists, "That file is a private key, so it was not replaced."));
        }
        let plain = Zeroizing::new(serde_json::to_vec(&c).map_err(|_| AppError::new(Code::Internal, "The backup could not be made."))?);
        let sealed = tokio::task::spawn_blocking(move || seal(&plain, &passphrase)).await.map_err(|_| AppError::new(Code::Internal, "The backup could not be made."))??;
        files::replace(&path, &sealed, 0o600).map_err(|e| AppError::io("save the backup", &e))?;
        Ok(Some(path))
    }

    /// Adds what the backup holds to what is here. Nothing here is removed or replaced.
    pub async fn restore_backup(&self, path: &Path, passphrase: Secret) -> Result<Restored> {
        let doing = |e: std::io::Error| AppError::io("read the backup", &e);
        if std::fs::metadata(path).map_err(doing)?.len() > MAX_FILE {
            return Err(AppError::invalid("That is not a Patchbay backup."));
        }
        let file = std::fs::read(path).map_err(doing)?;
        let plain = tokio::task::spawn_blocking(move || open(&file, &passphrase)).await.map_err(|_| AppError::new(Code::Internal, "The backup could not be read."))??;
        let c: Contents = serde_json::from_slice(&plain).map_err(|_| AppError::invalid("This backup was made by a newer version of Patchbay."))?;
        self.merge(c)
    }

    fn merge(&self, mut c: Contents) -> Result<Restored> {
        self.rescan_keys()?;
        let home = self.paths.home.display().to_string();
        let aliases: Vec<String> = self.config_entries().0.into_iter().map(|e| e.alias).collect();
        let mut done = Restored::default();
        let mut to_save: Vec<(String, Secret)> = vec![];
        self.store.write(|db| {
            // Ids in the backup, and what they are called here.
            let mut ids: HashMap<String, String> = HashMap::new();
            if db.hosts.is_empty() {
                // A fresh start. These two are agreed to on each computer, never brought along.
                let (touch_id, local_terminal) = (db.settings.touch_id, db.settings.local_terminal);
                db.settings = Settings { touch_id, local_terminal, ..c.settings.clone() };
            }
            for w in c.workspaces.drain(..) {
                let here = db.workspaces.iter().find(|x| x.id == w.id || x.name.eq_ignore_ascii_case(&w.name)).map(|x| x.id.clone());
                ids.insert(w.id.clone(), here.clone().unwrap_or_else(|| w.id.clone()));
                if here.is_none() {
                    db.workspaces.push(w);
                }
            }
            for mut k in c.keys.drain(..) {
                swap_home(&mut k, |p| to_home(p, &home));
                let same = |x: &&mut KeyRecord| x.id == k.id || (k.fingerprint.is_some() && x.fingerprint == k.fingerprint);
                let saved = c.secrets.remove(&passphrase_account(&k.id));
                let id = match db.keys.iter_mut().find(same) {
                    Some(x) => {
                        if let Some(s) = saved.filter(|_| !x.has_saved_passphrase) {
                            x.has_saved_passphrase = true;
                            to_save.push((passphrase_account(&x.id), s));
                        }
                        x.id.clone()
                    }
                    None => {
                        k.has_saved_passphrase = saved.is_some();
                        to_save.extend(saved.map(|s| (passphrase_account(&k.id), s)));
                        let id = k.id.clone();
                        db.keys.push(k.clone());
                        id
                    }
                };
                ids.insert(k.id, id);
            }
            let place = |h: &Host| h.profile(None).map(|p| (p.hostname.clone(), p.port, p.username.clone()));
            let mut fresh = vec![];
            for h in c.hosts.drain(..) {
                match db.hosts.iter().find(|x| x.id == h.id || (x.name == h.name && place(x) == place(&h))) {
                    Some(x) => {
                        ids.insert(h.id, x.id.clone());
                        done.kept += 1;
                    }
                    None => {
                        ids.insert(h.id.clone(), h.id.clone());
                        fresh.push(h);
                    }
                }
            }
            let here = |id: &String| ids.get(id).cloned();
            for mut h in fresh {
                if validate::host(&mut h).is_err() {
                    continue;
                }
                h.workspace_id = h.workspace_id.as_ref().and_then(here);
                h.config_origin = h.config_origin.filter(|o| aliases.contains(&o.alias));
                for p in &mut h.profiles {
                    p.key_id = p.key_id.as_ref().and_then(here);
                    for j in &mut p.jumps {
                        if let Jump::Host { host_id, .. } = j {
                            *host_id = here(host_id).unwrap_or_else(|| host_id.clone());
                        }
                    }
                    let account = password_account(&h.id, &p.id);
                    let saved = c.secrets.remove(&account);
                    p.has_saved_password = saved.is_some();
                    to_save.extend(saved.map(|s| (account, s)));
                    let account = sudo_account(&h.id, &p.id);
                    let saved = c.secrets.remove(&account);
                    p.has_saved_sudo = saved.is_some();
                    to_save.extend(saved.map(|s| (account, s)));
                    for u in &mut p.users {
                        let account = user_account(&h.id, &p.id, &u.name);
                        let saved = c.secrets.remove(&account);
                        u.has_saved_password = saved.is_some();
                        to_save.extend(saved.map(|s| (account, s)));
                    }
                    if let Some(k) = p.key_id.as_ref().filter(|_| p.auth == AuthMethod::Key).and_then(|id| db.keys.iter().find(|k| k.id == *id)) {
                        let there = [&k.private_path, &k.public_path].into_iter().flatten().any(|p| Path::new(p).exists());
                        if !there && !done.missing_keys.contains(&k.name) {
                            done.missing_keys.push(k.name.clone());
                        }
                    }
                }
                db.ignored_aliases.retain(|a| h.config_origin.as_ref().is_none_or(|o| o.alias != *a));
                db.hosts.push(h);
                done.hosts += 1;
            }
            for mut f in c.forwards.drain(..) {
                let Some(host_id) = here(&f.host_id).filter(|id| db.hosts.iter().any(|h| h.id == *id)) else { continue };
                f.host_id = host_id;
                let valid = validate::forward(&mut f).is_ok();
                let same = |x: &Forward| x.id == f.id || (&x.host_id, x.kind, x.listen_port) == (&f.host_id, f.kind, f.listen_port);
                if valid && !db.forwards.iter().any(same) {
                    db.forwards.push(f);
                }
            }
            for mut d in c.databases.drain(..) {
                let Some(host_id) = here(&d.host_id).filter(|id| db.hosts.iter().any(|h| h.id == *id)) else { continue };
                d.host_id = host_id;
                let account = database_account(&d.id);
                let saved = c.secrets.remove(&account);
                d.has_saved_password = saved.is_some();
                let place = |x: &SavedDatabase| (x.host_id.clone(), x.kind, x.container.clone(), x.host.clone(), x.port, x.username.clone(), x.database.clone());
                if databases::check(&mut d).is_ok() && !db.databases.iter().any(|x| x.id == d.id || place(x) == place(&d)) {
                    to_save.extend(saved.map(|s| (account, s)));
                    db.databases.push(d);
                }
            }
            for mut s in c.commands.drain(..) {
                if validate::command(&mut s).is_ok() && !db.commands.iter().any(|x| x.id == s.id || x.command == s.command) {
                    db.commands.push(s);
                    done.commands += 1;
                }
            }
            Ok(())
        })?;
        for (account, s) in to_save {
            if self.secrets.set(&account, &s).is_ok() {
                done.passwords += 1;
            }
        }
        self.platform.changed();
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_mean_the_same_on_another_computer() {
        let (home, key, other) = if cfg!(windows) { (r"C:\Users\me", r"C:\Users\me\.ssh\work\id", r"C:\Users\mel\id") } else { ("/Users/me", "/Users/me/.ssh/work/id", "/Users/mel/id") };
        assert_eq!(from_home(key, home), "~/.ssh/work/id");
        assert_eq!(to_home("~/.ssh/work/id", home), key);
        assert_eq!((from_home(other, home), to_home(other, home)), (other.to_string(), other.to_string()));
    }

    #[test]
    fn locking() {
        let a = seal(b"hello", "correct horse").unwrap();
        let b = seal(b"hello", "correct horse").unwrap();
        assert_ne!(a, b, "a new salt and nonce each time");
        assert_eq!(&**open(&a, "correct horse").unwrap(), b"hello");
        assert!(open(&a, "wrong horse").is_err());
        assert!(open(b"nonsense", "x").is_err());
        assert!(!a.windows(5).any(|w| w == b"hello"));
        // A change anywhere is noticed, in the head as well as in the body.
        for i in [MAGIC.len(), MAGIC.len() + SALT + 1, a.len() - 1] {
            let mut bad = a.clone();
            bad[i] ^= 1;
            assert!(open(&bad, "correct horse").is_err(), "{i}");
        }
    }
}
