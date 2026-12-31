//! From an address to a verified, signed-in connection.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use russh::client::{self, ChannelOpenHandle, DisconnectReason, Handle, Msg, Session};
use russh::keys::ssh_key::certificate::CertType;
use russh::keys::{Algorithm, Certificate, EcdsaCurve, HashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, Disconnect, Names, Preferred, SshId};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use super::auth::{self, AuthContext};
use super::forward::Target;
use super::prompt::{Answer, Question, Ui};
use super::{ConnectionInfo, Event, Stage, x11};
use crate::agent::Agent;
use crate::error::{AppError, Code, Result};
use crate::known_hosts::{KnownHosts, Verdict, fingerprint, wildcard};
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
    /// A program on this computer that carries the connection. Already agreed to by the user.
    pub proxy_command: Option<String>,
    /// Sign in with the chosen key or not at all. Used to prove that a key works.
    pub only_key: bool,
}

/// Who a connection belongs to, so that a second window onto the same place can use it too.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Identity {
    pub host_id: String,
    pub profile_id: String,
    pub key_id: Option<String>,
}

pub struct Connection {
    /// Jump hosts first. They must stay open for as long as the last one is used.
    chain: Vec<Handle<Client>>,
    pub info: ConnectionInfo,
    pub identity: Identity,
    shared: Arc<Shared>,
    /// Killed when the connection is dropped.
    _proxy: Option<Proxy>,
}

/// What a finished command said.
pub struct Output {
    pub status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// The last line of its complaint, safe to show.
    pub fn complaint(&self) -> String {
        last_line(&String::from_utf8_lossy(&self.stderr))
    }
}

fn last_line(s: &str) -> String {
    printable(s.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default(), 300)
}

/// More than this from a helper command means something has gone wrong.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

impl Connection {
    pub fn target(&self) -> &Handle<Client> {
        self.chain.last().expect("a connection has at least one hop")
    }

    /// Why the connection ended, if the server or the network ended it.
    pub fn end_reason(&self) -> Option<String> {
        self.shared.ended.lock().unwrap().clone()
    }

    pub fn is_dead(&self) -> bool {
        self.target().is_closed() || self.shared.gone.is_cancelled()
    }

    /// Finishes when the server or the network ends the connection, and says why.
    pub async fn ended(&self) -> String {
        loop {
            tokio::select! {
                () = self.shared.gone.cancelled() => break,
                () = tokio::time::sleep(Duration::from_secs(1)) => if self.target().is_closed() { break },
            }
        }
        self.end_reason().unwrap_or_else(|| "The connection was lost.".into())
    }

    /// Connections the server receives on `port` go to `target`.
    pub fn send_remote_port(&self, port: u32, target: Option<Target>) {
        let mut map = self.shared.remote_ports.lock().unwrap();
        match target {
            Some(t) => map.insert(port, t),
            None => map.remove(&port),
        };
    }

    /// Lets the server ask this agent to sign, for as long as the connection lasts.
    pub fn offer_agent(&self, socket: PathBuf) {
        *self.shared.agent_socket.lock().unwrap() = Some(socket);
    }

    /// Lets programs on the server show windows on this display, for as long as the connection lasts.
    pub fn offer_display(&self, display: x11::Display) {
        self.shared.x11.lock().unwrap().get_or_insert_with(|| x11::Forward::new(display));
    }

    /// The password the server is to use for the display, if one is offered.
    pub fn display_cookie(&self) -> Option<String> {
        self.shared.x11.lock().unwrap().as_ref().map(x11::Forward::cookie_hex)
    }

    /// Runs one command to its end, with `input` as its standard input.
    pub async fn exec(&self, command: &str, input: &[u8], limit: Duration) -> Result<Output> {
        let lost = || AppError::new(Code::ConnectionLost, self.end_reason().unwrap_or_else(|| "The connection was lost.".into()));
        let work = async {
            let mut ch = self.target().channel_open_session().await.map_err(|_| {
                if self.is_dead() { lost() } else { AppError::new(Code::ChannelRefused, "The server refused to run a command.") }
            })?;
            ch.exec(true, command).await.map_err(|_| lost())?;
            if !input.is_empty() {
                ch.data_bytes(Bytes::copy_from_slice(input)).await.map_err(|_| lost())?;
            }
            ch.eof().await.map_err(|_| lost())?;
            let mut out = Output { status: None, stdout: vec![], stderr: vec![] };
            let mut answered = false;
            while let Some(m) = ch.wait().await {
                match m {
                    ChannelMsg::Data { data } => out.stdout.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, .. } => out.stderr.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => (out.status, answered) = (Some(exit_status), true),
                    ChannelMsg::ExitSignal { .. } => (out.status, answered) = (Some(255), true),
                    ChannelMsg::Success => answered = true,
                    ChannelMsg::Failure => {
                        return Err(AppError::new(Code::ChannelRefused, "The server does not allow commands for this account."));
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
                if out.stdout.len() + out.stderr.len() > MAX_OUTPUT {
                    return Err(AppError::new(Code::Internal, "The server sent far more than expected."));
                }
            }
            if !answered && self.is_dead() { Err(lost()) } else { Ok(out) }
        };
        tokio::time::timeout(limit, work).await.unwrap_or_else(|_| Err(AppError::new(Code::Timeout, "The server took too long to answer.")))
    }

    pub async fn close(&self) {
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
    gone: CancellationToken,
    info: Mutex<ConnectionInfo>,
    remote_ports: Mutex<HashMap<u32, Target>>,
    agent_socket: Mutex<Option<PathBuf>>,
    x11: Mutex<Option<x11::Forward>>,
}

pub struct Client {
    hostname: String,
    port: u16,
    known: KnownHosts,
    ui: Ui,
    shared: Arc<Shared>,
}

fn revoked_key(hostname: &str) -> AppError {
    AppError::new(Code::HostKeyRevoked, format!("{hostname} presented a key that is marked as revoked in known_hosts."))
        .hint("Do not sign in. Ask the server\u{2019}s administrator what happened.")
}

/// The type name at the start of a public key in wire format, such as `ssh-ed25519`.
fn wire_type(key: &[u8]) -> String {
    let n = key.get(..4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    key.get(4..4 + n).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// Whether a certificate from a trusted authority really stands for this server. The signature,
/// the dates, the names and everything it demands all have to fit.
fn certified(cert: &Certificate, host: &str, now: u64) -> std::result::Result<(), &'static str> {
    let authority = cert.signature_key().fingerprint(HashAlg::Sha256);
    if cert.cert_type() != CertType::Host {
        return Err("is meant for a person, not for a server");
    }
    if now < cert.valid_after() {
        return Err("is not valid yet");
    }
    if now >= cert.valid_before() {
        return Err("has expired");
    }
    if !cert.valid_principals().iter().any(|p| wildcard(&p.to_lowercase(), &host.to_lowercase())) {
        return Err("was made for another server");
    }
    if cert.critical_options().iter().next().is_some() {
        return Err("has conditions that Patchbay does not know");
    }
    // SHA-1 signatures can be forged.
    if matches!(cert.signature().algorithm(), Algorithm::Rsa { hash: None }) || cert.validate_at(now, [&authority]).is_err() {
        return Err("has a signature that is not valid");
    }
    Ok(())
}

impl Client {
    async fn verify_certificate(&self, cert: &Certificate) -> Result<()> {
        let unreadable = |_| AppError::new(Code::HostKeyRejected, "The server\u{2019}s certificate could not be read.");
        let key = PublicKey::from(cert.public_key().clone()).to_bytes().map_err(unreadable)?;
        let authority = PublicKey::from(cert.signature_key().clone()).to_bytes().map_err(unreadable)?;
        let revoked = |k: &[u8]| self.known.is_revoked(&self.hostname, self.port, k);
        if !self.known.authorities_for(&self.hostname, self.port).contains(&authority) && !revoked(&authority) {
            // Signed by someone unknown, so only the key itself counts, as in ssh.
            return self.verify(&key).await;
        }
        if revoked(&key) || revoked(&authority) {
            return Err(revoked_key(&self.hostname));
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        certified(cert, &self.hostname, now).map_err(|why| {
            AppError::new(Code::HostKeyRejected, format!("The certificate of {} {why}.", self.hostname))
                .hint("Nothing was sent to the server. Ask whoever runs it for a new certificate.")
        })?;
        let mut i = self.shared.info.lock().unwrap();
        i.host_key_algorithm = wire_type(&key);
        i.host_key_fingerprint = fingerprint(&key);
        i.vouched_by = Some(fingerprint(&authority));
        Ok(())
    }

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
                return Err(revoked_key(&self.hostname));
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
            PublicKeyOrCertificate::Certificate(c) => self.verify_certificate(c).await,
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
        self.shared.gone.cancel();
        result
    }

    /// Someone connected to a port the server listens on for us.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        // Dropping `reply` refuses, so a port nobody asked for leads nowhere.
        if let Some(target) = self.shared.remote_ports.lock().unwrap().get(&port).cloned() {
            tokio::spawn(target.receive(channel, reply));
        }
        Ok(())
    }

    /// A program on the server wants a signature. Refused unless this connection offered it.
    async fn server_channel_open_x11(&mut self, channel: Channel<Msg>, _: &str, _: u32, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        let Some(display) = self.shared.x11.lock().unwrap().clone() else { return Ok(()) };
        tokio::spawn(async move {
            reply.accept().await;
            display.show(channel).await;
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        let Some(path) = self.shared.agent_socket.lock().unwrap().clone() else { return Ok(()) };
        tokio::spawn(async move {
            Agent::lend(&path, async |found| {
                if !found {
                    reply.reject(ChannelOpenFailure::ConnectFailed).await;
                    return None;
                }
                reply.accept().await;
                Some(channel.into_stream())
            })
            .await;
        });
        Ok(())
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
/// SHA-1 signatures (`ssh-rsa`) are left out. Certificates are asked for only where an authority
/// is trusted, because nobody else could judge them.
fn preferred(known_types: &[String], certificates: bool) -> Preferred {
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
    let host_key_certificates = if certificates { keys.clone() } else { vec![] };
    Preferred { key: keys.into(), host_key_certificates: host_key_certificates.into(), ..Preferred::DEFAULT }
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
            .hint("The machine is reachable, but nothing is listening there. Check the port."),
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
    config.preferred = preferred(&known.known_types(&hop.hostname, hop.port), !known.authorities_for(&hop.hostname, hop.port).is_empty());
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

/// A value put into a proxy command. The command goes through a shell, so only characters that
/// mean nothing to one are let in.
fn token(what: &str, v: &str) -> Result<String> {
    if v.is_empty() || v.starts_with('-') || !v.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:@".contains(c)) {
        return Err(AppError::invalid(format!("The {what} \u{201c}{}\u{201d} cannot be used with a proxy command.", printable(v, 80)))
            .hint("Use only letters, digits, dots, hyphens and underscores."));
    }
    Ok(v.to_string())
}

/// Fills in `%h`, `%p`, `%r`, `%n` and `%%`, as ssh does.
pub fn expand_proxy(command: &str, hostname: &str, port: u16, username: &str) -> Result<String> {
    let mut out = String::new();
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('h' | 'n') => out.push_str(&token("hostname", hostname)?),
            Some('p') => out.push_str(&port.to_string()),
            Some('r') => out.push_str(&token("username", username)?),
            other => {
                return Err(AppError::invalid(format!("The proxy command uses \u{201c}%{}\u{201d}, which Patchbay does not know.", other.map(String::from).unwrap_or_default()))
                    .hint("It can use %h for the hostname, %p for the port and %r for the username."));
            }
        }
    }
    Ok(out)
}

/// A running proxy command.
struct Proxy {
    _child: Child,
    /// On Windows a shell cannot hand over to the program, so both are ended.
    #[cfg(windows)]
    _all: crate::job::Job,
}

type ProxyStream = tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>;

/// The shell that runs a proxy command, as ssh would.
#[cfg(not(windows))]
fn proxy_shell(command: &str) -> Command {
    // An app opened from the Dock does not get the PATH that a terminal has.
    let path = format!("{}:/opt/homebrew/bin:/usr/local/bin", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into()));
    let mut c = Command::new("/bin/sh");
    c.args(["-c", &format!("exec {command}")]).env("PATH", path);
    c
}

#[cfg(windows)]
fn proxy_shell(command: &str) -> Command {
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let mut c = Command::new(crate::external::windows::system("cmd.exe").unwrap_or_else(|| "cmd.exe".into()));
    // With /s it takes off the outer quotes and nothing else.
    c.raw_arg(format!("/d /s /c \"{command}\"")).creation_flags(CREATE_NO_WINDOW);
    c
}

/// Starts the program and talks to the server through its input and output.
fn start_proxy(command: &str) -> Result<(Proxy, ProxyStream, Arc<Mutex<String>>)> {
    let mut child = proxy_shell(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::io("start the proxy command", &e))?;
    let (Some(stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return Err(AppError::new(Code::Internal, "The proxy command could not be used."));
    };
    let said = Arc::new(Mutex::new(String::new()));
    let copy = said.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        while let Ok(n @ 1..) = stderr.read(&mut buf).await {
            let mut s = copy.lock().unwrap();
            if s.len() < 8_000 {
                s.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }
    });
    let proxy = Proxy {
        #[cfg(windows)]
        _all: child.raw_handle().ok_or_else(|| std::io::ErrorKind::NotFound.into()).and_then(crate::job::Job::around).map_err(|e| AppError::io("start the proxy command", &e))?,
        _child: child,
    };
    Ok((proxy, tokio::io::join(stdout, stdin), said))
}

/// Connects through every hop in turn. The last hop is the target.
pub async fn connect(hops: &[Hop], known: &KnownHosts, ui: &Ui, ctx: &AuthContext) -> Result<Connection> {
    let work = async {
        let mut chain: Vec<Handle<Client>> = vec![];
        let mut last = None;
        let mut proxy = None;
        let mut address = None;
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
            let (mut handle, shared) = match (chain.last(), &hop.proxy_command) {
                (Some(_), Some(_)) => {
                    return Err(AppError::invalid(format!("\u{201c}{}\u{201d} uses a proxy command, so it has to be the first machine on the way.", hop.label)));
                }
                (None, Some(command)) => {
                    stage(Stage::Connecting);
                    let command = expand_proxy(command, &hop.hostname, hop.port, &hop.username).map_err(placed)?;
                    let (child, stream, said) = start_proxy(&command).map_err(placed)?;
                    proxy = Some(child);
                    stage(Stage::Verifying);
                    match handshake(hop, stream, known, ui).await {
                        Ok(done) => done,
                        Err(e) => {
                            let why = last_line(&said.lock().unwrap());
                            return Err(placed(if matches!(e.code, Code::ConnectionLost | Code::NotSsh | Code::Timeout) {
                                let e = AppError::new(e.code, "The proxy command did not lead to an SSH server.");
                                e.hint(if why.is_empty() { "Try the same command in a terminal.".into() } else { format!("It said: {why}") })
                            } else {
                                e
                            }));
                        }
                    }
                }
                (None, None) => {
                    let tcp = open_tcp(&hop.hostname, hop.port, hop.timeout, stage).await.map_err(placed)?;
                    address = tcp.peer_addr().ok().map(|a| a.ip().to_canonical().to_string());
                    stage(Stage::Verifying);
                    handshake(hop, tcp, known, ui).await.map_err(placed)?
                }
                (Some(through), None) => {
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
            let (how, with_key) = auth::authenticate(&mut handle, hop, ui, ctx).await.map_err(|e| {
                // A dropped connection looks like a refusal to the auth layer.
                let ended = shared.ended.lock().unwrap().clone();
                placed(match (e.code, ended) {
                    (Code::ConnectionLost, Some(why)) => AppError { message: why, ..e },
                    _ => e,
                })
            })?;
            {
                let mut info = shared.info.lock().unwrap();
                (info.signed_in_with, info.key_fingerprint) = (how, with_key);
            }
            chain.push(handle);
            last = Some(shared);
        }
        let shared = last.ok_or_else(|| AppError::new(Code::Internal, "There is nothing to connect to."))?;
        let mut info = shared.info.lock().unwrap().clone();
        info.hops = hops.len();
        info.address = address.filter(|_| hops.len() == 1);
        Ok(Connection { chain, info, identity: Identity::default(), shared, _proxy: proxy })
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
    fn proxy_commands_are_filled_in_safely() {
        assert_eq!(expand_proxy("nc -X 5 %h %p # 100%%", "a.example", 22, "me").unwrap(), "nc -X 5 a.example 22 # 100%");
        assert_eq!(expand_proxy("x %r@%h", "fe80::1", 1, "me").unwrap(), "x me@fe80::1");
        for bad in ["$(id)", "a;b", "a b", "-oX", "a`b`", "a|b", "", "a\nb", "\u{e9}"] {
            assert!(expand_proxy("nc %h %p", bad, 22, "me").is_err(), "{bad}");
            assert!(expand_proxy("nc %r", "h", 22, bad).is_err(), "{bad}");
        }
        // A name that is not used does no harm.
        assert!(expand_proxy("nc fixed 22", "$(id)", 22, "me").is_ok());
        assert!(expand_proxy("nc %d", "h", 22, "me").is_err());
        assert!(expand_proxy("nc %", "h", 22, "me").is_err());
    }

    #[test]
    fn known_key_types_come_first_and_sha1_never() {
        let p = preferred(&["ssh-rsa".to_string()], false);
        assert!(matches!(p.key[0], Algorithm::Rsa { hash: Some(HashAlg::Sha512) }));
        assert!(matches!(p.key[2], Algorithm::Ed25519));
        assert!(!p.key.contains(&Algorithm::Rsa { hash: None }));
        assert_eq!(preferred(&[], false).key[0], Algorithm::Ed25519);
        assert!(p.host_key_certificates.is_empty() && preferred(&[], true).host_key_certificates.len() == 6);
    }

    /// `findstr` stands in for a program that carries a connection: it hands back what it is given.
    #[cfg(windows)]
    #[tokio::test]
    async fn proxy_commands_go_through_the_shell_and_end_with_the_connection() {
        use tokio::io::AsyncWriteExt;
        // The quotes and the second command only work if the shell gets the line as it was written.
        let (proxy, mut stream, said) = start_proxy(r#"echo to the user>&2& findstr "one""#).unwrap();
        stream.write_all(b"one a b\r\ntwo\r\n").await.unwrap();
        stream.shutdown().await.unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).await.unwrap();
        assert_eq!(out.trim_end(), "one a b");
        assert_eq!(said.lock().unwrap().trim(), "to the user");
        drop(proxy);
        // The program started by the shell has the other end of the output. It only closes with it.
        let (proxy, mut stream, _) = start_proxy("ping -n 60 127.0.0.1").unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(proxy);
        let left = async { while stream.read(&mut [0; 1024]).await.is_ok_and(|n| n > 0) {} };
        tokio::time::timeout(Duration::from_secs(5), left).await.expect("both have ended");
    }
}
