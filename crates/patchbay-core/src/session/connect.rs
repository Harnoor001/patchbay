//! From an address to a verified, signed-in connection.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, DisconnectReason, Handle, Session};
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PublicKeyOrCertificate};
use russh::{Disconnect, Names, Preferred, SshId};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::auth::{self, AuthContext};
use super::prompt::{Answer, Question, Ui};
use super::{ConnectionInfo, Event, Stage};
use crate::error::{AppError, Code, Result};
use crate::known_hosts::{KnownHosts, Verdict, fingerprint};
use crate::model::{AuthMethod, KeyRecord};
use crate::secrets::Secret;
use crate::validate::printable;

/// One machine on the way, with everything needed to sign in to it.
#[derive(Clone)]
pub struct Hop {
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub key: Option<KeyRecord>,
    pub timeout: Duration,
    pub keepalive: Option<Duration>,
    /// Host and profile, when this hop is saved and so may have a saved password.
    pub saved_as: Option<(String, String)>,
    pub has_saved_password: bool,
    /// Typed in the form for this attempt only.
    pub given_password: Option<Secret>,
}

pub struct Connection {
    /// Jump hosts first. They must stay open for as long as the last one is used.
    chain: Vec<Handle<Client>>,
    pub info: ConnectionInfo,
    shared: Arc<Shared>,
}

impl Connection {
    pub fn target(&self) -> &Handle<Client> {
        self.chain.last().expect("a connection has at least one hop")
    }

    /// Why the connection ended, if the server or the network ended it.
    pub fn end_reason(&self) -> Option<String> {
        self.shared.ended.lock().unwrap().clone()
    }

    pub async fn close(self) {
        for h in self.chain.iter().rev() {
            let bye = h.disconnect(Disconnect::ByApplication, "", "en");
            let _ = tokio::time::timeout(Duration::from_millis(500), bye).await;
        }
    }
}

#[derive(Default)]
pub struct Shared {
    /// Set when the server's key was turned down, to explain the protocol error that follows.
    refusal: Mutex<Option<AppError>>,
    ended: Mutex<Option<String>>,
    info: Mutex<ConnectionInfo>,
}

pub struct Client {
    hostname: String,
    port: u16,
    known: KnownHosts,
    ui: Ui,
    shared: Arc<Shared>,
}

/// The type name at the start of a public key in wire format, such as `ssh-ed25519`.
fn wire_type(key: &[u8]) -> String {
    let n = key.get(..4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    key.get(4..4 + n).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

impl Client {
    async fn verify(&self, key: &[u8]) -> Result<()> {
        let algorithm = wire_type(key);
        let print = fingerprint(key);
        {
            let mut i = self.shared.info.lock().unwrap();
            i.host_key_algorithm = algorithm.clone();
            i.host_key_fingerprint = print.clone();
        }
        let (status, known) = match self.known.check(&self.hostname, self.port, &algorithm, key) {
            Verdict::Trusted => return Ok(()),
            Verdict::Revoked => {
                return Err(AppError::new(Code::HostKeyRevoked, format!("{} presented a key that is marked as revoked in known_hosts.", self.hostname))
                    .hint("Do not sign in. Ask the server\u{2019}s administrator what happened."));
            }
            Verdict::Unknown => ("unknown", vec![]),
            Verdict::OtherTypes(k) => ("otherTypes", k),
            Verdict::Changed(k) => ("changed", k),
        };
        let changed = status == "changed";
        let question = Question::HostKey {
            host: self.hostname.clone(),
            port: self.port,
            algorithm: algorithm.clone(),
            fingerprint: print,
            status,
            known,
        };
        let refused = || {
            AppError::new(Code::HostKeyRejected, if changed {
                "Stopped, because this server\u{2019}s identity has changed."
            } else {
                "Stopped, because you did not trust this server\u{2019}s key."
            })
            .hint("Nothing was sent to the server: no username, key or password.")
        };
        match self.ui.ask(question).await {
            Ok(Answer::Trust) if changed => self.known.replace(&self.hostname, self.port, &algorithm, key),
            Ok(Answer::Trust) => self.known.trust(&self.hostname, self.port, &algorithm, key),
            Ok(Answer::TrustOnce) => Ok(()),
            _ => Err(refused()),
        }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, presented: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let result = match presented {
            PublicKeyOrCertificate::PublicKey { key, .. } => match key.to_bytes() {
                Ok(bytes) => self.verify(&bytes).await,
                Err(_) => Err(AppError::new(Code::HostKeyRejected, "The server\u{2019}s key could not be read.")),
            },
            // Never asked for, so a server that sends one is not following the protocol.
            PublicKeyOrCertificate::Certificate(_) => {
                Err(AppError::new(Code::HostKeyRejected, "The server sent a certificate Patchbay did not ask for."))
            }
        };
        match result {
            Ok(()) => Ok(true),
            Err(e) => {
                *self.shared.refusal.lock().unwrap() = Some(e);
                Ok(false)
            }
        }
    }

    async fn kex_done(&mut self, _: Option<&[u8]>, names: &Names, session: &mut Session) -> Result<(), Self::Error> {
        let mut i = self.shared.info.lock().unwrap();
        i.key_exchange = names.kex.as_ref().to_string();
        i.cipher = names.client_cipher.as_ref().to_string();
        i.server_version = printable(&String::from_utf8_lossy(session.remote_sshid()), 200).trim().to_string();
        Ok(())
    }

    async fn auth_banner(&mut self, banner: &str, _: &mut Session) -> Result<(), Self::Error> {
        let text = printable(banner, 8_000).trim().to_string();
        if !text.is_empty() {
            self.ui.sink.event(Event::Banner { text });
        }
        Ok(())
    }

    async fn disconnected(&mut self, reason: DisconnectReason<Self::Error>) -> Result<(), Self::Error> {
        let (text, result) = match reason {
            DisconnectReason::ReceivedDisconnect(d) => {
                let said = printable(&d.message, 300).trim().to_string();
                (if said.is_empty() { "The server ended the connection.".into() } else { format!("The server ended the connection: {said}") }, Ok(()))
            }
            DisconnectReason::Error(e) => (lost_because(&e), Err(e)),
        };
        self.shared.ended.lock().unwrap().get_or_insert(text);
        result
    }
}

fn lost_because(e: &russh::Error) -> String {
    use russh::Error as E;
    match e {
        E::KeepaliveTimeout | E::InactivityTimeout | E::ConnectionTimeout => "The server stopped responding.".into(),
        E::HUP | E::Disconnect => "The server closed the connection.".into(),
        E::IO(io) => match io.kind() {
            std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::UnexpectedEof => {
                "The connection was cut off.".into()
            }
            _ => "The network connection was lost.".into(),
        },
        _ => "The connection broke down.".into(),
    }
}

/// Our algorithm list with the key types we already know this host by at the front, as ssh does.
/// SHA-1 signatures (`ssh-rsa`) are left out.
fn preferred(known_types: &[String]) -> Preferred {
    let name = |a: &Algorithm| match a {
        Algorithm::Rsa { .. } => "ssh-rsa".to_string(),
        a => a.to_string(),
    };
    let mut keys = vec![
        Algorithm::Ed25519,
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP384 },
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP521 },
        Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
        Algorithm::Rsa { hash: Some(HashAlg::Sha256) },
    ];
    keys.sort_by_key(|a| !known_types.contains(&name(a)));
    Preferred { key: keys.into(), ..Preferred::DEFAULT }
}

/// Runs `work` for at most `limit`, not counting time spent waiting for the user to answer.
async fn within<T>(limit: Duration, ui: &Ui, work: impl Future<Output = T>) -> Option<T> {
    const STEP: Duration = Duration::from_millis(100);
    tokio::pin!(work);
    let mut spent = Duration::ZERO;
    loop {
        tokio::select! {
            out = &mut work => return Some(out),
            () = tokio::time::sleep(STEP) => {
                if !ui.is_waiting() {
                    spent += STEP;
                }
                if spent >= limit {
                    return None;
                }
            }
        }
    }
}

fn is_private_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_private() || v.is_link_local(),
        std::net::IpAddr::V6(v) => (v.segments()[0] & 0xfe00) == 0xfc00 || (v.segments()[0] & 0xffc0) == 0xfe80,
    }
}

pub fn explain_tcp(e: &std::io::Error, host: &str, port: u16, local: bool) -> AppError {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => AppError::new(Code::Refused, format!("{host} refused the connection on port {port}."))
            .hint("The machine is reachable, but SSH is not listening there. Check the port."),
        HostUnreachable | NetworkUnreachable | AddrNotAvailable | NetworkDown => {
            let e = AppError::new(Code::Unreachable, format!("{host} cannot be reached from this network."));
            if cfg!(target_os = "macos") && local {
                e.hint("Check your VPN or network. If other apps can reach it, allow Patchbay under System Settings, Privacy & Security, Local Network.")
            } else {
                e.hint("Check that you are online, and connected to the right VPN if it needs one.")
            }
        }
        TimedOut => timed_out(host, port),
        _ => AppError::new(Code::Unreachable, format!("Could not connect to {host}: {e}.")),
    }
}

fn timed_out(host: &str, port: u16) -> AppError {
    AppError::new(Code::Timeout, format!("{host} did not answer on port {port}."))
        .hint("It may be switched off, behind a firewall, or only reachable through a VPN or a jump host.")
}

/// Tries each address the name resolves to.
pub async fn open_tcp(host: &str, port: u16, limit: Duration, mut stage: impl FnMut(Stage)) -> Result<TcpStream> {
    stage(Stage::Resolving);
    let dns = |_| {
        AppError::new(Code::Dns, format!("No machine called \u{201c}{host}\u{201d} was found."))
            .hint("Check the spelling, and that you are on the right network or VPN.")
    };
    let addrs: Vec<_> = match tokio::time::timeout(limit, tokio::net::lookup_host((host, port))).await {
        Ok(r) => r.map_err(dns)?.collect(),
        Err(_) => return Err(dns(std::io::ErrorKind::TimedOut.into())),
    };
    if addrs.is_empty() {
        return Err(dns(std::io::ErrorKind::NotFound.into()));
    }
    stage(Stage::Connecting);
    let share = (limit / addrs.len() as u32).max(Duration::from_secs(3)).min(limit);
    let mut last = None;
    for a in addrs {
        match tokio::time::timeout(share, TcpStream::connect(a)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Ok(Err(e)) => last = Some(explain_tcp(&e, host, port, is_private_address(a.ip()))),
            Err(_) => last = Some(timed_out(host, port)),
        }
    }
    Err(last.unwrap_or_else(|| timed_out(host, port)))
}

fn explain_handshake(e: russh::Error, hop: &Hop, shared: &Shared) -> AppError {
    use russh::Error as E;
    if let Some(refusal) = shared.refusal.lock().unwrap().take() {
        return refusal;
    }
    match e {
        E::Version => AppError::new(Code::NotSsh, format!("Something answered on port {}, but it is not an SSH server.", hop.port))
            .hint("Check the port number."),
        E::NoCommonAlgo { .. } => AppError::new(Code::NoCommonAlgorithm, format!("{} only offers outdated encryption that is no longer safe.", hop.hostname))
            .hint("Update the SSH server on that machine."),
        E::HUP | E::Disconnect | E::IO(_) | E::RecvError => {
            AppError::new(Code::ConnectionLost, format!("{} closed the connection before SSH could start.", hop.hostname))
                .hint("It may be limiting new connections or blocking your address. Wait a minute and try again.")
        }
        _ => AppError::new(Code::ConnectionLost, format!("Could not agree on a secure connection with {}.", hop.hostname)),
    }
}

async fn handshake<S>(hop: &Hop, stream: S, known: &KnownHosts, ui: &Ui) -> Result<(Handle<Client>, Arc<Shared>)>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut config = client::Config::default();
    config.client_id = SshId::Standard(concat!("SSH-2.0-Patchbay_", env!("CARGO_PKG_VERSION")).into());
    config.keepalive_interval = hop.keepalive;
    config.keepalive_max = 3;
    config.nodelay = true;
    config.preferred = preferred(&known.known_types(&hop.hostname, hop.port));
    let shared = Arc::new(Shared::default());
    let client = Client {
        hostname: hop.hostname.clone(),
        port: hop.port,
        known: known.clone(),
        ui: ui.clone(),
        shared: shared.clone(),
    };
    match within(hop.timeout, ui, client::connect_stream(Arc::new(config), stream, client)).await {
        Some(Ok(h)) => Ok((h, shared)),
        Some(Err(e)) => Err(explain_handshake(e, hop, &shared)),
        None => Err(AppError::new(Code::Timeout, format!("{} accepted the connection but did not finish the SSH handshake.", hop.hostname))
            .hint("The machine may be overloaded, or the port may belong to something else.")),
    }
}

/// Connects through every hop in turn. The last hop is the target.
pub async fn connect(hops: &[Hop], known: &KnownHosts, ui: &Ui, ctx: &AuthContext) -> Result<Connection> {
    let work = async {
        let mut chain: Vec<Handle<Client>> = vec![];
        let mut last = None;
        for (i, hop) in hops.iter().enumerate() {
            let stage = |stage| {
                ui.sink.event(Event::Stage { stage, hop: i + 1, hops: hops.len(), label: hop.label.clone() });
            };
            // Say which machine failed when there is more than one.
            let placed = |e: AppError| {
                if hops.len() == 1 || matches!(e.code, Code::Cancelled) || i + 1 == hops.len() {
                    e
                } else {
                    AppError { message: format!("At the jump host {}: {}", hop.label, e.message), ..e }
                }
            };
            let (mut handle, shared) = match chain.last() {
                None => {
                    let tcp = open_tcp(&hop.hostname, hop.port, hop.timeout, stage).await.map_err(placed)?;
                    stage(Stage::Verifying);
                    handshake(hop, tcp, known, ui).await.map_err(placed)?
                }
                Some(through) => {
                    stage(Stage::Connecting);
                    let open = through.channel_open_direct_tcpip(hop.hostname.clone(), hop.port.into(), "127.0.0.1", 0);
                    let channel = match tokio::time::timeout(hop.timeout, open).await {
                        Ok(Ok(c)) => c,
                        Ok(Err(e)) => return Err(placed(explain_jump(&e, &hops[i - 1], hop))),
                        Err(_) => return Err(placed(timed_out(&hop.hostname, hop.port))),
                    };
                    stage(Stage::Verifying);
                    handshake(hop, channel.into_stream(), known, ui).await.map_err(placed)?
                }
            };
            stage(Stage::Authenticating);
            let how = auth::authenticate(&mut handle, hop, ui, ctx).await.map_err(|e| {
                // A dropped connection looks like a refusal to the auth layer.
                let ended = shared.ended.lock().unwrap().clone();
                placed(match (e.code, ended) {
                    (Code::ConnectionLost, Some(why)) => AppError { message: why, ..e },
                    _ => e,
                })
            })?;
            shared.info.lock().unwrap().signed_in_with = how;
            chain.push(handle);
            last = Some(shared);
        }
        let shared = last.ok_or_else(|| AppError::new(Code::Internal, "There is nothing to connect to."))?;
        let mut info = shared.info.lock().unwrap().clone();
        info.hops = hops.len();
        Ok(Connection { chain, info, shared })
    };
    tokio::select! {
        r = work => r,
        () = ui.cancel.cancelled() => Err(AppError::cancelled()),
    }
}

fn explain_jump(e: &russh::Error, through: &Hop, to: &Hop) -> AppError {
    use russh::ChannelOpenFailure as F;
    let base = |why: &str| AppError::new(Code::JumpFailed, format!("{} could not reach {}: {why}.", through.label, to.hostname));
    match e {
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => {
            base("it does not allow connections to be passed on").hint("The jump host needs AllowTcpForwarding switched on.")
        }
        russh::Error::ChannelOpenFailure(F::ConnectFailed) => {
            base("the connection failed").hint(format!("Check that {} is right as seen from {}.", to.hostname, through.label))
        }
        _ => base("the jump host refused"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_key_types_come_first_and_sha1_never() {
        let p = preferred(&["ssh-rsa".to_string()]);
        assert!(matches!(p.key[0], Algorithm::Rsa { hash: Some(HashAlg::Sha512) }));
        assert!(matches!(p.key[2], Algorithm::Ed25519));
        assert!(!p.key.contains(&Algorithm::Rsa { hash: None }));
        assert_eq!(preferred(&[]).key[0], Algorithm::Ed25519);
    }
}
