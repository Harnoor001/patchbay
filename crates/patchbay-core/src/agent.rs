//! The running ssh-agent, if there is one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use russh::keys::agent::{AgentIdentity, client::{AgentClient, AgentStream}};
use russh::keys::{PrivateKey, PublicKey};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::{AppError, Code, Result};
use crate::keys;
use crate::validate::printable;

pub type Client = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

/// An agent that has stopped answering must not freeze the app.
const PATIENCE: Duration = Duration::from_secs(5);

/// Where Windows' own agent listens, and others such as 1Password's in its place.
#[cfg(windows)]
const PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

#[derive(Debug, Clone, Default)]
pub struct Agent {
    /// A socket, or a named pipe on Windows.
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

/// Opens the agent's pipe. For a moment after someone else has connected, it is busy.
#[cfg(windows)]
async fn pipe(path: &Path) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let busy = |e: &std::io::Error| e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32);
    let end = tokio::time::Instant::now() + PATIENCE;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(path) {
            Err(e) if busy(&e) && tokio::time::Instant::now() < end => tokio::time::sleep(Duration::from_millis(50)).await,
            r => return r,
        }
    }
}

fn unavailable() -> AppError {
    AppError::new(Code::AgentUnavailable, "No SSH agent is running.").hint(if cfg!(windows) {
        "Turn on \u{201c}OpenSSH Authentication Agent\u{201d} in the Services app, or pick a key file for this connection."
    } else {
        "Start one with \u{201c}eval $(ssh-agent)\u{201d}, or pick a key file for this connection."
    })
}

impl Agent {
    pub fn from_env() -> Self {
        let socket = std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from);
        // Git's and Cygwin's shells set this to a socket of their own, which Windows cannot open.
        #[cfg(windows)]
        let socket = Some(socket.filter(|s| s.to_string_lossy().starts_with(r"\\.\pipe\")).unwrap_or_else(|| PIPE.into()));
        Self { socket }
    }

    /// Lets a program on a server talk to the agent at `path` through `there`. `ready` runs once
    /// the agent has answered.
    pub async fn lend<S: AsyncRead + AsyncWrite + Unpin>(path: &Path, there: impl AsyncFnOnce(bool) -> Option<S>) {
        #[cfg(unix)]
        let agent = tokio::net::UnixStream::connect(path).await;
        #[cfg(windows)]
        let agent = pipe(path).await;
        let Ok(mut agent) = agent else {
            there(false).await;
            return;
        };
        let Some(mut there) = there(true).await else { return };
        #[cfg(unix)]
        let _ = tokio::io::copy_bidirectional(&mut agent, &mut there).await;
        // Half of a pipe cannot be closed, so the agent would never learn that the server is done.
        #[cfg(windows)]
        {
            let ((mut from_agent, mut to_agent), (mut from_there, mut to_there)) = (tokio::io::split(&mut agent), tokio::io::split(&mut there));
            tokio::select! {
                _ = tokio::io::copy(&mut from_there, &mut to_agent) => {}
                _ = tokio::io::copy(&mut from_agent, &mut to_there) => {}
            }
        }
    }

    pub async fn connect(&self) -> Result<Client> {
        let path = self.socket.as_ref().ok_or_else(unavailable)?;
        #[cfg(unix)]
        let connecting = AgentClient::connect_uds(path);
        #[cfg(windows)]
        let connecting = AgentClient::connect_named_pipe(path);
        tokio::time::timeout(PATIENCE, connecting)
            .await
            .map_err(|_| unavailable())?
            .map(AgentClient::dynamic)
            .map_err(|_| unavailable())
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
