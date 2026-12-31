//! Questions the SSH layer has to ask the person: is this server right, what is the password.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::{Event, Sink};
use crate::error::{AppError, Result};
use crate::known_hosts::KnownKey;
use crate::model::new_id;
use crate::secrets::Secret;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Question {
    HostKey {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        /// "unknown", "otherTypes" or "changed".
        status: &'static str,
        known: Vec<KnownKey>,
    },
    /// The certificate of a server that nobody this computer trusts vouches for.
    Certificate {
        host: String,
        port: u16,
        fingerprint: String,
        /// The one that was trusted until now, if this is another.
        known: Option<String>,
        why: String,
    },
    Password {
        username: String,
        host: String,
        /// Why it is being asked, when that is not obvious.
        reason: Option<String>,
        can_save: bool,
    },
    Passphrase {
        key_name: String,
        path: String,
        reason: Option<String>,
        can_save: bool,
    },
    Interactive {
        username: String,
        host: String,
        name: String,
        instructions: String,
        fields: Vec<Field>,
        reason: Option<String>,
        can_save: bool,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub label: String,
    pub visible: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Answer {
    Cancel,
    /// Trust this key and remember it (replacing an older one if it changed).
    Trust,
    TrustOnce,
    Secret {
        value: Secret,
        #[serde(default)]
        remember: bool,
    },
    Interactive {
        values: Vec<Secret>,
        #[serde(default)]
        remember: bool,
    },
}

#[derive(Default)]
pub struct Prompts(Mutex<HashMap<String, oneshot::Sender<Answer>>>);

impl Prompts {
    pub fn answer(&self, id: &str, answer: Answer) -> Result<()> {
        let tx = self.0.lock().unwrap().remove(id);
        tx.and_then(|tx| tx.send(answer).ok())
            .ok_or_else(|| AppError::invalid("That question is no longer open."))
    }
}

/// How one connection attempt talks to the person who started it.
#[derive(Clone)]
pub struct Ui {
    pub sink: Arc<dyn Sink>,
    pub prompts: Arc<Prompts>,
    pub cancel: CancellationToken,
    waiting: Arc<AtomicUsize>,
}

impl Ui {
    pub fn new(sink: Arc<dyn Sink>, prompts: Arc<Prompts>, cancel: CancellationToken) -> Self {
        Self { sink, prompts, cancel, waiting: Arc::default() }
    }

    /// True while a question is open. Network timeouts do not count that time.
    pub fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) > 0
    }

    pub async fn ask(&self, question: Question) -> Result<Answer> {
        let id = new_id();
        let (tx, rx) = oneshot::channel();
        self.prompts.0.lock().unwrap().insert(id.clone(), tx);
        self.waiting.fetch_add(1, Ordering::Relaxed);
        self.sink.event(Event::Prompt { id: id.clone(), question });
        let answer = tokio::select! {
            a = rx => a.unwrap_or(Answer::Cancel),
            () = self.cancel.cancelled() => Answer::Cancel,
        };
        self.waiting.fetch_sub(1, Ordering::Relaxed);
        self.prompts.0.lock().unwrap().remove(&id);
        self.sink.event(Event::PromptClosed { id });
        match answer {
            Answer::Cancel => Err(AppError::cancelled()),
            a => Ok(a),
        }
    }
}
