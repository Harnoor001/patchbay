//! The way to a server that does not speak SSH: straight there, or through machines that do.

use std::net::IpAddr;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};

use super::auth::AuthContext;
use super::connect::{self, Connection, Hop};
use super::prompt::Ui;
use super::{Event, Stage};
use crate::error::{AppError, Code, Result};
use crate::known_hosts::KnownHosts;

pub trait Wire: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Wire for T {}
pub type Stream = Box<dyn Wire>;

pub struct Place<'a> {
    pub label: &'a str,
    pub hostname: &'a str,
    pub port: u16,
    pub timeout: Duration,
    pub keepalive: Option<Duration>,
}

/// The way there. It has to stay in reach for as long as anything uses it.
pub struct Way {
    through: Option<Connection>,
    hops: usize,
}

impl Way {
    pub async fn open(jumps: &[Hop], known: &KnownHosts, ui: &Ui, ctx: &AuthContext) -> Result<Self> {
        let through = if jumps.is_empty() { None } else { Some(connect::connect(jumps, known, ui, ctx).await?) };
        Ok(Self { through, hops: jumps.len() + 1 })
    }

    pub fn hops(&self) -> usize {
        self.hops
    }

    /// Another connection to the same machine, on any port, and the address its name led to. That is
    /// not known when another machine is in between.
    pub async fn to(&self, p: &Place<'_>, mut stage: impl FnMut(Stage)) -> Result<(Stream, Option<IpAddr>)> {
        let Some(through) = &self.through else {
            let tcp = connect::open_tcp(p.hostname, p.port, p.timeout, stage).await?;
            if let Some(every) = p.keepalive {
                let alive = socket2::TcpKeepalive::new().with_time(every).with_interval(every);
                let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&alive);
            }
            let address = tcp.peer_addr().ok().map(|a| a.ip());
            return Ok((Box::new(tcp), address));
        };
        stage(Stage::Connecting);
        let open = through.target().channel_open_direct_tcpip(p.hostname.to_string(), p.port.into(), "127.0.0.1", 0);
        match tokio::time::timeout(p.timeout, open).await {
            Ok(Ok(c)) => Ok((Box::new(c.into_stream()), None)),
            Ok(Err(_)) => Err(AppError::new(Code::JumpFailed, format!("The last jump host could not reach {} on port {}.", p.hostname, p.port))
                .hint("Check the address and port as seen from that jump host.")),
            Err(_) => Err(AppError::new(Code::Timeout, format!("{} did not answer on port {}.", p.hostname, p.port))),
        }
    }

    /// Finishes when the way there is cut off, and says why.
    pub async fn ended(&self) -> String {
        match &self.through {
            Some(c) => c.ended().await,
            None => std::future::pending().await,
        }
    }

    pub async fn close(&self) {
        if let Some(c) = &self.through {
            c.close().await;
        }
    }
}

/// Says how far it is, in the same words as an SSH connection.
pub fn stages<'a>(ui: &'a Ui, label: &'a str, hops: usize) -> impl FnMut(Stage) + 'a {
    move |stage| ui.sink.event(Event::Stage { stage, hop: hops, hops, label: label.to_string() })
}
