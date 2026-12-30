//! Live SSH connections.
//!
//! `connect` builds a verified, authenticated connection (through jump hosts if needed),
//! `auth` proves who the user is, `prompt` asks questions, `shell` runs the terminal.

pub mod auth;
pub mod connect;
pub mod prompt;
pub mod shell;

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
    /// For example "key lab_dgx" or "password".
    pub signed_in_with: String,
    pub hops: usize,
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
