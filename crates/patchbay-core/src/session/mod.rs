//! Live SSH connections.
//!
//! `connect` builds a verified, authenticated connection (through jump hosts if needed),
//! `auth` proves who the user is, `prompt` asks questions, `shell` runs the terminal. One
//! connection can also carry `files`, `forward` (ports), `stats`, `install` (keys) and `access`
//! (whose keys are there).
//! `reach` finds the way to a server that does not speak SSH, for `telnet` and for `ftp`, which reads
//! what servers say about their files with `listing` and is encrypted by `tls`. `serial` needs no way.

pub mod access;
pub mod auth;
pub mod connect;
pub mod disk;
pub mod files;
pub mod forward;
pub mod ftp;
pub mod here;
pub mod install;
pub mod listing;
pub mod local;
pub mod prompt;
pub mod reach;
pub mod scp;
pub mod serial;
pub mod shell;
pub mod stats;
pub mod switch;
pub mod telnet;
pub mod tls;
pub mod x11;

use bytes::Bytes;
use serde::Serialize;

use crate::error::AppError;
use prompt::Question;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Resolving,
    Connecting,
    Verifying,
    Authenticating,
    OpeningShell,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub server_version: String,
    pub key_exchange: String,
    pub cipher: String,
    pub host_key_algorithm: String,
    pub host_key_fingerprint: String,
    /// The authority whose certificate vouches for the server, if one does.
    pub vouched_by: Option<String>,
    /// For example "key lab_dgx" or "password".
    pub signed_in_with: String,
    /// The key that was accepted, if it was a key.
    pub key_fingerprint: Option<String>,
    pub hops: usize,
    /// The IP address its name led to. Not known when another machine is in between.
    pub address: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
    /// `hop` counts from 1. With no jump hosts there is one hop.
    Stage { stage: Stage, hop: usize, hops: usize, label: String },
    Prompt { id: String, question: Question },
    PromptClosed { id: String },
    /// The server's own sign-in notice.
    Banner { text: String },
    /// Something worth knowing that did not stop the connection.
    Notice { message: String },
    Connected { info: ConnectionInfo },
    /// A copy has moved on, finished or failed.
    Transfer { transfer: files::Transfer },
    /// How a port forward is doing.
    Forward { status: forward::Status },
    Stats { stats: stats::Stats },
    /// A key was put on the server, tried, and chosen for this host.
    Installed { added: bool, removed: usize },
    /// The keys that open an account on a server.
    Access { access: access::Access },
    /// The shell ended or the user disconnected.
    Closed { exit_status: Option<u32>, by_user: bool },
    /// The connection could not be made, or was lost.
    Failed { error: AppError, was_connected: bool },
}

/// Where a session's events and terminal output go.
pub trait Sink: Send + Sync {
    fn event(&self, event: Event);
    fn data(&self, bytes: Bytes);
}
