//! Saved passwords and passphrases. They go to the OS keychain and nowhere else.

use std::collections::HashMap;
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::error::{AppError, Code, Result};

pub type Secret = Zeroizing<String>;

pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<Secret>>;
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn delete(&self, account: &str) -> Result<()>;
}

pub fn password_account(host_id: &str, profile_id: &str) -> String {
    format!("password/{host_id}/{profile_id}")
}

/// The password of another user on the same server.
pub fn user_account(host_id: &str, profile_id: &str, user: &str) -> String {
    format!("user/{host_id}/{profile_id}/{user}")
}

/// The password for sudo, where it is not the one for signing in.
pub fn sudo_account(host_id: &str, profile_id: &str) -> String {
    format!("sudo/{host_id}/{profile_id}")
}

pub fn database_account(id: &str) -> String {
    format!("database/{id}")
}

/// Everything saved for one profile.
pub fn profile_accounts(host_id: &str, p: &crate::model::Profile) -> Vec<String> {
    let own = p.has_saved_password.then(|| password_account(host_id, &p.id));
    let sudo = p.has_saved_sudo.then(|| sudo_account(host_id, &p.id));
    own.into_iter().chain(sudo).chain(p.users.iter().filter(|u| u.has_saved_password).map(|u| user_account(host_id, &p.id, &u.name))).collect()
}

pub fn passphrase_account(key_id: &str) -> String {
    format!("passphrase/{key_id}")
}

/// macOS Keychain, Windows Credential Manager or the Linux Secret Service.
pub struct Keychain {
    pub service: String,
}

impl Keychain {
    fn entry(&self, account: &str) -> Result<keyring::Entry> {
        #[cfg(not(windows))]
        return keyring::Entry::new(&self.service, account).map_err(|e| explain(&e));
        #[cfg(windows)]
        {
            if keyring::Entry::store_status().is_err() {
                return Err(explain(&keyring::Error::NoDefaultStore));
            }
            // By default, a work account's saved credentials follow it to other computers.
            let here_only = HashMap::from([("persistence", "Local")]);
            let inner = keyring_core::Entry::new_with_modifiers(&self.service, account, &here_only).map_err(|e| explain(&e))?;
            Ok(keyring::Entry { inner })
        }
    }
}

fn explain(e: &keyring::Error) -> AppError {
    // The error type can carry the raw secret in one variant, so its text is never forwarded.
    let why = match e {
        keyring::Error::NoStorageAccess(_) => "access was denied, or it is locked",
        keyring::Error::NoDefaultStore => "it is not available on this computer",
        _ => "it refused the request",
    };
    let store = if cfg!(windows) { "Windows Credential Manager" } else { "the system keychain" };
    AppError::new(Code::SecretStore, format!("Could not use {store}: {why}."))
        .hint("You can still connect by typing the password each time.")
}

impl SecretStore for Keychain {
    fn get(&self, account: &str) -> Result<Option<Secret>> {
        match self.entry(account)?.get_password() {
            Ok(s) => Ok(Some(Zeroizing::new(s))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(explain(&e)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.entry(account)?.set_password(secret).map_err(|e| explain(&e))
    }

    fn delete(&self, account: &str) -> Result<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(explain(&e)),
        }
    }
}

/// For tests: forgets everything when dropped.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, Secret>>);

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<Secret>> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.0.lock().unwrap().insert(account.into(), Zeroizing::new(secret.into()));
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

#[doc(hidden)]
pub fn secret_for_tests(s: &str) -> Secret {
    Zeroizing::new(s.to_string())
}
