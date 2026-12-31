//! Signing in: key files, the agent, passwords and keyboard-interactive, including servers
//! that want more than one of them.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Kbd};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{MethodKind, MethodSet};

use super::Event;
use super::connect::{Client, Hop};
use super::prompt::{Answer, Field, Question, Ui};
use crate::agent::Agent;
use crate::error::{AppError, Code, Result};
use crate::keys::{self, Unlock};
use crate::model::{AuthMethod, KeyRecord, now_ms};
use crate::secrets::{Secret, SecretStore, passphrase_account, password_account};
use crate::validate::printable;

/// Stands between a saved secret and its use: Touch ID, when it is switched on.
pub trait Gate: Send + Sync {
    fn pass(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send>>;
}

/// Told when a secret is saved, so the saved "there is one" flag can follow.
pub trait SavedFlags: Send + Sync {
    fn password_saved(&self, host_id: &str, profile_id: &str);
    fn passphrase_saved(&self, key_id: &str);
}

#[derive(Clone)]
pub struct AuthContext {
    pub agent: Agent,
    pub secrets: Arc<dyn SecretStore>,
    pub flags: Arc<dyn SavedFlags>,
    pub gate: Arc<dyn Gate>,
}

impl AuthContext {
    async fn saved(&self, account: &str) -> Result<Option<Secret>> {
        self.gate.pass().await?;
        self.secrets.get(account)
    }
}

const TRIES: usize = 3;
/// Servers usually hang up after six failed attempts. Leave room for a password.
const MAX_AGENT_KEYS: usize = 5;

enum Step {
    Done,
    /// Accepted, but the server wants something else as well.
    More(MethodSet),
    Refused(MethodSet),
}

impl From<AuthResult> for Step {
    fn from(r: AuthResult) -> Self {
        match r {
            AuthResult::Success => Step::Done,
            AuthResult::Failure { remaining_methods, partial_success: true } => Step::More(remaining_methods),
            AuthResult::Failure { remaining_methods, .. } => Step::Refused(remaining_methods),
        }
    }
}

fn cut_off() -> AppError {
    AppError::new(Code::ConnectionLost, "The server closed the connection during sign-in.")
        .hint("It may allow only a few attempts. Wait a moment, then try again.")
}

struct Attempt<'a> {
    handle: &'a mut Handle<Client>,
    hop: &'a Hop,
    ui: &'a Ui,
    ctx: &'a AuthContext,
    how: Vec<String>,
    /// The fingerprint of the key that was accepted.
    with_key: Option<String>,
    /// What the server last said it accepts.
    methods: MethodSet,
    /// Why a key could not be used, shown if a password is asked for instead.
    key_problem: Option<String>,
    save_password: Option<Secret>,
}

/// Returns how the user was signed in, in words, and the fingerprint of the key if there was one.
pub async fn authenticate(handle: &mut Handle<Client>, hop: &Hop, ui: &Ui, ctx: &AuthContext) -> Result<(String, Option<String>)> {
    let mut a = Attempt { handle, hop, ui, ctx, how: vec![], with_key: None, methods: MethodSet::empty(), key_problem: None, save_password: None };
    a.run().await?;
    if let (Some(secret), Some((host, profile))) = (a.save_password.take(), &hop.saved_as) {
        match ctx.secrets.set(&password_account(host, profile), &secret) {
            Ok(()) => ctx.flags.password_saved(host, profile),
            Err(e) => ui.sink.event(Event::Notice { message: format!("Signed in, but the password was not saved. {}", e.message) }),
        }
    }
    Ok((if a.how.is_empty() { "nothing: the server asked for no proof".into() } else { a.how.join(", then ") }, a.with_key))
}

impl Attempt<'_> {
    fn lost(&self, methods: &MethodSet) -> bool {
        methods.is_empty() && self.handle.is_closed()
    }

    async fn run(&mut self) -> Result<()> {
        // Asking with no proof is how a client learns which methods the server accepts.
        let mut methods = match self.handle.authenticate_none(&self.hop.username).await.map_err(|_| cut_off())?.into() {
            Step::Done => return Ok(()),
            Step::More(m) | Step::Refused(m) => m,
        };
        if self.lost(&methods) {
            return Err(cut_off());
        }
        let first = methods.clone();
        let mut key_allowed = self.hop.auth != AuthMethod::Password;
        let mut password_allowed = true;
        if self.hop.only_key {
            // Proving a key works: a password would prove nothing.
            password_allowed = false;
        }
        loop {
            self.methods = methods.clone();
            let step = if key_allowed && methods.contains(&MethodKind::PublicKey) {
                key_allowed = false;
                self.with_key().await?
            } else if password_allowed && methods.contains(&MethodKind::Password) {
                password_allowed = false;
                self.with_password().await?
            } else if !self.hop.only_key && methods.contains(&MethodKind::KeyboardInteractive) {
                self.with_questions().await?
            } else {
                return Err(self.refused(&first));
            };
            match step {
                Step::Done => return Ok(()),
                Step::More(_) if self.hop.only_key => return Ok(()),
                Step::More(m) => {
                    // A second factor. If the first was a password, a key may be the second.
                    key_allowed |= m.contains(&MethodKind::PublicKey) && self.hop.key.is_some() && !self.how.iter().any(|h| h.starts_with("key"));
                    methods = m;
                }
                Step::Refused(m) if self.lost(&m) => return Err(cut_off()),
                Step::Refused(m) => methods = m,
            }
        }
    }

    fn refused(&self, methods: &MethodSet) -> AppError {
        let accepts: Vec<&str> = methods
            .iter()
            .map(|m| match m {
                MethodKind::PublicKey => "an SSH key",
                MethodKind::Password | MethodKind::KeyboardInteractive => "a password",
                MethodKind::GssapiWithMic => "Kerberos",
                MethodKind::HostBased => "host-based sign-in",
                MethodKind::None => "nothing",
            })
            .fold(vec![], |mut v, m| {
                if !v.contains(&m) {
                    v.push(m);
                }
                v
            });
        let user = &self.hop.username;
        let what = self.key_problem.clone().unwrap_or_else(|| match self.hop.auth {
            AuthMethod::Password => format!("{} does not accept passwords for {user}.", self.hop.hostname),
            _ => format!("{} did not let {user} sign in.", self.hop.hostname),
        });
        let hint = match self.hop.auth {
            AuthMethod::Password if !accepts.contains(&"a password") => {
                format!("It accepts {}. Edit the host and choose a key.", accepts.join(" or "))
            }
            _ if methods.contains(&MethodKind::PublicKey) => {
                format!("Check the username, and that this key\u{2019}s public half is in ~/.ssh/authorized_keys for {user} on the server.")
            }
            _ => format!("The server accepts {}.", if accepts.is_empty() { "no method Patchbay supports".into() } else { accepts.join(" or ") }),
        };
        AppError::new(Code::AuthFailed, what).hint(hint)
    }

    // ---- keys -------------------------------------------------------------------------------

    async fn with_key(&mut self) -> Result<Step> {
        match (self.hop.auth, self.hop.key.clone()) {
            (AuthMethod::Agent, preferred) => self.with_agent(preferred).await,
            (_, Some(k)) => self.with_key_file(&k).await,
            (_, None) => {
                self.key_problem = Some("No key is chosen for this connection.".into());
                self.with_agent(None).await.or_else(|e| match e.code {
                    Code::AgentUnavailable => Ok(Step::Refused(self.other_methods())),
                    _ => Err(e),
                })
            }
        }
    }

    /// For when no key could be tried: whatever else the server accepts.
    fn other_methods(&self) -> MethodSet {
        let mut m = self.methods.clone();
        m.remove(MethodKind::PublicKey);
        m
    }

    async fn rsa_hash(&self) -> Option<HashAlg> {
        self.handle.best_supported_rsa_hash().await.ok().flatten().flatten().or(Some(HashAlg::Sha256))
    }

    async fn with_key_file(&mut self, k: &KeyRecord) -> Result<Step> {
        let label = format!("key {}", k.name);
        // If the agent already holds this key, no passphrase is needed. This is also the only way
        // to use keys kept in a password manager or on a hardware token.
        if let Some(print) = &k.fingerprint {
            let held = self.ctx.agent.identities().await.unwrap_or_default();
            if let Some((public, _)) = held.into_iter().find(|(p, _)| keys::fingerprint(p) == *print) {
                match self.sign_with_agent(&public).await {
                    Ok(Step::Refused(m)) => {
                        self.key_problem = Some(format!("{} did not accept the key \u{201c}{}\u{201d}.", self.hop.hostname, k.name));
                        return Ok(Step::Refused(m));
                    }
                    Ok(step) => {
                        self.how.push(format!("{label} (from the agent)"));
                        self.with_key = Some(print.clone());
                        return Ok(step);
                    }
                    // The agent would not sign, for example because a request was dismissed.
                    Err(e) if self.handle.is_closed() => return Err(e),
                    Err(_) => {}
                }
            }
        }
        let Some(path) = k.private_path.as_ref().map(PathBuf::from) else {
            return Err(AppError::new(Code::KeyMissing, format!("Only the public half of \u{201c}{}\u{201d} is on this computer.", k.name))
                .hint("Load the key into your SSH agent, or choose another key for this connection."));
        };
        let key = self.unlock(k, &path).await?;
        let print = keys::fingerprint(key.public_key());
        let hash = self.rsa_hash().await;
        let certificate = keys::certificate(&path).filter(|c| c.public_key() == key.public_key().key_data());
        let expired = certificate.as_ref().is_some_and(|c| c.valid_before() <= now_ms().unsigned_abs() / 1000);
        if let (Some(cert), false) = (certificate, expired) {
            let signer = PrivateKeyWithHashAlg::new(Arc::new(key.clone()), hash);
            match Step::from(self.handle.authenticate_openssh_cert(&self.hop.username, signer, cert).await.map_err(|_| cut_off())?) {
                Step::Refused(m) if self.lost(&m) => return Err(cut_off()),
                // The server may know the key itself, or not know the authority.
                Step::Refused(_) => {}
                step => {
                    self.how.push(format!("{label} and its certificate"));
                    self.with_key = Some(print);
                    return Ok(step);
                }
            }
        }
        let result = self
            .handle
            .authenticate_publickey(&self.hop.username, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
            .await
            .map_err(|_| cut_off())?;
        let step = Step::from(result);
        match &step {
            Step::Refused(_) => {
                let also = if expired { " Its certificate has expired." } else { "" };
                self.key_problem = Some(format!("{} did not accept the key \u{201c}{}\u{201d}.{also}", self.hop.hostname, k.name));
            }
            _ => {
                self.how.push(label);
                self.with_key = Some(print);
            }
        }
        Ok(step)
    }

    async fn unlock(&self, k: &KeyRecord, path: &Path) -> Result<PrivateKey> {
        let load = |pass: Option<Secret>| {
            let path = path.to_path_buf();
            // Deriving the key from a passphrase is deliberately slow.
            async move {
                tokio::task::spawn_blocking(move || keys::load_private(&path, pass.as_deref().map(String::as_str)))
                    .await
                    .unwrap_or_else(|_| Err(Unlock::Failed(AppError::new(Code::Internal, "Could not read the key."))))
            }
        };
        let mut reason = None;
        match load(None).await {
            Ok(k) => return Ok(k),
            Err(Unlock::Failed(e)) => return Err(e),
            Err(_) => {}
        }
        if k.has_saved_passphrase {
            match self.ctx.saved(&passphrase_account(&k.id)).await {
                Ok(Some(saved)) => match load(Some(saved)).await {
                    Ok(k) => return Ok(k),
                    Err(Unlock::Failed(e)) => return Err(e),
                    Err(_) => reason = Some("The saved passphrase no longer unlocks this key.".to_string()),
                },
                Ok(None) => {}
                Err(e) => reason = Some(e.message),
            }
        }
        for _ in 0..TRIES {
            let q = Question::Passphrase {
                key_name: k.name.clone(),
                path: path.display().to_string(),
                reason: reason.take(),
                can_save: true,
            };
            let Answer::Secret { value, remember } = self.ui.ask(q).await? else { return Err(AppError::cancelled()) };
            match load(Some(value.clone())).await {
                Ok(key) => {
                    if remember {
                        match self.ctx.secrets.set(&passphrase_account(&k.id), &value) {
                            Ok(()) => self.ctx.flags.passphrase_saved(&k.id),
                            Err(e) => self.ui.sink.event(Event::Notice { message: e.message }),
                        }
                    }
                    return Ok(key);
                }
                Err(Unlock::Failed(e)) => return Err(e),
                Err(_) => reason = Some("That passphrase does not unlock this key.".into()),
            }
        }
        Err(AppError::new(Code::KeyEncrypted, format!("The key \u{201c}{}\u{201d} stayed locked after {TRIES} tries.", k.name)))
    }

    async fn sign_with_agent(&mut self, public: &PublicKey) -> Result<Step> {
        let mut agent = self.ctx.agent.connect().await?;
        let hash = if public.algorithm().is_rsa() { self.rsa_hash().await } else { None };
        self.handle
            .authenticate_publickey_with(&self.hop.username, public.clone(), hash, &mut agent)
            .await
            .map(Step::from)
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent did not sign the request."))
    }

    async fn with_agent(&mut self, preferred: Option<KeyRecord>) -> Result<Step> {
        let mut held = self.ctx.agent.identities().await?;
        let wanted = preferred.as_ref().and_then(|k| k.fingerprint.clone());
        held.sort_by_key(|(k, _)| Some(keys::fingerprint(k)) != wanted);
        if held.is_empty() {
            self.key_problem = Some("The SSH agent holds no keys.".into());
            return Ok(Step::Refused(self.other_methods()));
        }
        let count = held.len();
        let mut last = self.other_methods();
        for (public, comment) in held.into_iter().take(MAX_AGENT_KEYS) {
            match self.sign_with_agent(&public).await {
                Ok(Step::Refused(m)) if self.lost(&m) => return Err(cut_off()),
                Ok(Step::Refused(m)) => last = m,
                Ok(step) => {
                    let name = printable(&comment, 80);
                    self.how.push(if name.is_empty() { "key from the agent".into() } else { format!("key {name} from the agent") });
                    self.with_key = Some(keys::fingerprint(&public));
                    return Ok(step);
                }
                Err(e) if self.handle.is_closed() => return Err(e),
                Err(_) => {}
            }
        }
        self.key_problem = Some(match count {
            1 => format!("{} did not accept the key in your SSH agent.", self.hop.hostname),
            n if n > MAX_AGENT_KEYS => format!("{} did not accept the first {MAX_AGENT_KEYS} of {n} keys in your SSH agent.", self.hop.hostname),
            n => format!("{} did not accept any of the {n} keys in your SSH agent.", self.hop.hostname),
        });
        Ok(Step::Refused(last))
    }

    // ---- passwords --------------------------------------------------------------------------

    /// The password typed in the form or saved in the keychain, once.
    async fn ready_password(&self) -> (Option<Secret>, Option<String>) {
        if let Some(p) = &self.hop.given_password {
            return (Some(p.clone()), None);
        }
        match (&self.hop.saved_as, self.hop.has_saved_password) {
            (Some((host, profile)), true) => match self.ctx.saved(&password_account(host, profile)).await {
                Ok(p) => (p, None),
                Err(e) => (None, Some(e.message)),
            },
            _ => (None, None),
        }
    }

    async fn with_password(&mut self) -> Result<Step> {
        let (mut ready, mut reason) = self.ready_password().await;
        if reason.is_none() {
            reason = self.key_problem.clone();
        }
        let mut asked = 0;
        loop {
            let (value, remember) = match ready.take() {
                Some(p) => (p, false),
                None if asked >= TRIES => {
                    return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the password for {}.", self.hop.hostname, self.hop.username))
                        .hint("Check the username as well as the password."));
                }
                None => {
                    asked += 1;
                    let q = Question::Password {
                        username: self.hop.username.clone(),
                        host: self.hop.label.clone(),
                        reason: reason.take(),
                        can_save: self.hop.saved_as.is_some(),
                    };
                    match self.ui.ask(q).await? {
                        Answer::Secret { value, remember } => (value, remember),
                        _ => return Err(AppError::cancelled()),
                    }
                }
            };
            let result = self.handle.authenticate_password(&self.hop.username, value.as_str()).await.map_err(|_| cut_off())?;
            match Step::from(result) {
                Step::Refused(m) if self.lost(&m) => return Err(cut_off()),
                // Some servers stop offering passwords after a failure.
                Step::Refused(m) if !m.contains(&MethodKind::Password) => return Ok(Step::Refused(m)),
                Step::Refused(_) => {
                    reason = Some(if asked == 0 { "The saved password was not accepted." } else { "That password was not accepted." }.into());
                }
                step => {
                    self.how.push("password".into());
                    if remember {
                        self.save_password = Some(value);
                    }
                    return Ok(step);
                }
            }
        }
    }

    /// Keyboard-interactive: the server sends its own questions. Often just the password,
    /// sometimes a one-time code.
    async fn with_questions(&mut self) -> Result<Step> {
        let (mut ready, mut reason) = self.ready_password().await;
        if self.how.iter().any(|h| h == "password") {
            ready = None;
        } else if reason.is_none() {
            reason = self.key_problem.clone();
        }
        for round in 0.. {
            let mut reply = self
                .handle
                .authenticate_keyboard_interactive_start(&self.hop.username, None)
                .await
                .map_err(|_| cut_off())?;
            let mut to_save = None;
            let mut answered = false;
            let step = loop {
                let (name, instructions, prompts) = match reply {
                    Kbd::Success => break Step::Done,
                    Kbd::Failure { remaining_methods, partial_success: true } => break Step::More(remaining_methods),
                    Kbd::Failure { remaining_methods, .. } => break Step::Refused(remaining_methods),
                    Kbd::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
                };
                let is_password = prompts.len() == 1 && !prompts[0].echo && prompts[0].prompt.to_lowercase().contains("password");
                let values: Vec<Secret> = if prompts.is_empty() {
                    vec![]
                } else if let Some(p) = ready.take_if(|_| is_password) {
                    vec![p]
                } else {
                    answered = true;
                    let q = Question::Interactive {
                        username: self.hop.username.clone(),
                        host: self.hop.label.clone(),
                        name: printable(&name, 200),
                        instructions: printable(&instructions, 2_000),
                        fields: prompts
                            .iter()
                            .map(|p| Field { label: printable(&p.prompt, 300).trim().trim_end_matches(':').to_string(), visible: p.echo })
                            .collect(),
                        reason: reason.take(),
                        can_save: is_password && self.hop.saved_as.is_some(),
                    };
                    match self.ui.ask(q).await? {
                        Answer::Interactive { mut values, remember } => {
                            values.resize_with(prompts.len(), Default::default);
                            if remember && is_password {
                                to_save = values.first().cloned();
                            }
                            values
                        }
                        _ => return Err(AppError::cancelled()),
                    }
                };
                // The protocol library takes plain strings. Ours are wiped when dropped.
                let plain = values.iter().map(|v| v.as_str().to_owned()).collect();
                reply = self.handle.authenticate_keyboard_interactive_respond(plain).await.map_err(|_| cut_off())?;
            };
            match step {
                Step::Refused(m) if self.lost(&m) => return Err(cut_off()),
                Step::Refused(m) if !m.contains(&MethodKind::KeyboardInteractive) => return Ok(Step::Refused(m)),
                Step::Refused(_) if round + 1 >= TRIES => {
                    return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the answers for {}.", self.hop.hostname, self.hop.username))
                        .hint("Check the username as well as the password."));
                }
                Step::Refused(_) => {
                    reason = Some(if answered { "That was not accepted." } else { "The saved password was not accepted." }.into());
                }
                step => {
                    self.how.push(if self.how.is_empty() { "password".into() } else { "a second factor".to_string() });
                    self.save_password = to_save.or(self.save_password.take());
                    return Ok(step);
                }
            }
        }
        unreachable!("the loop above returns after {TRIES} rounds")
    }
}
