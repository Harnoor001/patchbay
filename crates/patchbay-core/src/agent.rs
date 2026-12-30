//! The running ssh-agent, if there is one.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use russh::keys::agent::{AgentIdentity, client::{AgentClient, AgentStream}};
use russh::keys::{PrivateKey, PublicKey};
use serde::Serialize;

use crate::error::{AppError, Code, Result};
use crate::keys;
use crate::validate::printable;

pub type Client = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

/// An agent that has stopped answering must not freeze the app.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default)]
pub struct Agent {
    pub socket: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentKey {
    pub algorithm: String,
    pub bits: Option<u32>,
    pub fingerprint: String,
    pub comment: String,
}

fn unavailable() -> AppError {
    AppError::new(Code::AgentUnavailable, "No SSH agent is running.")
        .hint("Start one with \u{201c}eval $(ssh-agent)\u{201d}, or pick a key file for this connection.")
}

impl Agent {
    pub fn from_env() -> Self {
        Self { socket: std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from) }
    }

    pub async fn connect(&self) -> Result<Client> {
        #[cfg(unix)]
        {
            let path = self.socket.as_ref().ok_or_else(unavailable)?;
            tokio::time::timeout(PATIENCE, AgentClient::connect_uds(path))
                .await
                .map_err(|_| unavailable())?
                .map(AgentClient::dynamic)
                .map_err(|_| unavailable())
        }
        #[cfg(windows)]
        {
            tokio::time::timeout(PATIENCE, AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent"))
                .await
                .map_err(|_| unavailable())?
                .map(AgentClient::dynamic)
                .map_err(|_| unavailable())
        }
    }

    pub async fn identities(&self) -> Result<Vec<(PublicKey, String)>> {
        let mut c = self.connect().await?;
        let ids = tokio::time::timeout(PATIENCE, c.request_identities())
            .await
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent did not answer."))?
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent refused to list its keys."))?;
        Ok(ids
            .into_iter()
            .filter_map(|id| match id {
                AgentIdentity::PublicKey { key, comment } => Some((key, comment)),
                AgentIdentity::Certificate { .. } => None,
            })
            .collect())
    }

    pub async fn fingerprints(&self) -> HashSet<String> {
        let ids = self.identities().await.unwrap_or_default();
        ids.iter().map(|(k, _)| keys::fingerprint(k)).collect()
    }

    pub async fn list(&self) -> Result<Vec<AgentKey>> {
        Ok(self
            .identities()
            .await?
            .iter()
            .map(|(k, comment)| {
                let (algorithm, bits) = keys::describe(k);
                AgentKey { algorithm, bits, fingerprint: keys::fingerprint(k), comment: printable(comment, 200) }
            })
            .collect())
    }

    pub async fn add(&self, key: &PrivateKey) -> Result<()> {
        let mut c = self.connect().await?;
        tokio::time::timeout(PATIENCE, c.add_identity(key, &[]))
            .await
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent did not answer."))?
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent did not accept this key."))
    }

    pub async fn remove(&self, key: &PublicKey) -> Result<()> {
        let mut c = self.connect().await?;
        tokio::time::timeout(PATIENCE, c.remove_identity(key))
            .await
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent did not answer."))?
            .map_err(|_| AppError::new(Code::AgentUnavailable, "The SSH agent would not remove this key."))
    }
}
