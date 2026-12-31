//! Patchbay's engine. Everything that touches keys, secrets, known_hosts or the network is here,
//! behind [`Core`]. The desktop shell and the test bridge are both thin layers over
//! [`rpc::call`] and [`Core::open_session`].

#[cfg(windows)]
mod acl;
pub mod agent;
pub mod backup;
pub mod containers;
pub mod core;
pub mod databases;
pub mod error;
pub mod external;
pub mod files;
pub mod import;
#[cfg(windows)]
mod job;
pub mod keys;
pub mod known_hosts;
pub mod model;
pub mod rpc;
pub mod secrets;
pub mod session;
pub mod ssh_config;
pub mod store;
pub mod updates;
pub mod validate;

pub use crate::core::{Core, Paths, Platform};
pub use crate::error::{AppError, Code, Result};
