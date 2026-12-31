//! TLS, for servers that do not speak SSH. A certificate counts if this computer trusts it for that
//! name, or if the user has said yes to this very one. Until then nothing is sent.

use std::io;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ClientSessionMemoryCache, ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, NamedGroup, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsConnector;

use super::prompt::{Answer, Question, Ui};
use super::reach::Stream;
use crate::error::{AppError, Code, Result};

/// Remembers which certificates the user has said yes to.
pub trait Vouched: Send + Sync {
    /// The fingerprint of the certificate that is trusted for this server.
    fn known(&self, host: &str, port: u16) -> Option<String>;
    fn trust(&self, host: &str, port: u16, fingerprint: &str) -> Result<()>;
}

/// As `openssl x509 -fingerprint -sha256` shows it, so that it can be compared.
fn fingerprint(certificate: &[u8]) -> String {
    Sha256::digest(certificate).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Keeps what the server showed. Whether that is good enough is decided after the handshake, where
/// there is time to ask. That the server has the key for it is checked right here.
#[derive(Debug)]
struct Shown {
    provider: Arc<CryptoProvider>,
    chain: Mutex<Vec<CertificateDer<'static>>>,
}

impl ServerCertVerifier for Shown {
    fn verify_server_cert(&self, own: &CertificateDer<'_>, others: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        *self.chain.lock().unwrap() = std::iter::once(own).chain(others).map(|c| c.clone().into_owned()).collect();
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// What one connection can be continued with. The tickets of TLS 1.3 are kept here to know when
/// there is none left.
#[derive(Debug)]
struct Memory {
    rest: ClientSessionMemoryCache,
    tickets: Mutex<VecDeque<Tls13ClientSessionValue>>,
    had_some: AtomicBool,
}

/// Newer ones push out older ones.
const MOST_TICKETS: usize = 8;

impl ClientSessionStore for Memory {
    fn set_kx_hint(&self, name: ServerName<'static>, group: NamedGroup) {
        self.rest.set_kx_hint(name, group);
    }
    fn kx_hint(&self, name: &ServerName<'_>) -> Option<NamedGroup> {
        self.rest.kx_hint(name)
    }
    fn set_tls12_session(&self, name: ServerName<'static>, value: Tls12ClientSessionValue) {
        self.rest.set_tls12_session(name, value);
    }
    fn tls12_session(&self, name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        self.rest.tls12_session(name)
    }
    fn remove_tls12_session(&self, name: &ServerName<'static>) {
        self.rest.remove_tls12_session(name);
    }
    fn insert_tls13_ticket(&self, _: ServerName<'static>, value: Tls13ClientSessionValue) {
        let mut t = self.tickets.lock().unwrap();
        if t.len() == MOST_TICKETS {
            t.pop_front();
        }
        t.push_back(value);
        self.had_some.store(true, Ordering::Relaxed);
    }
    fn take_tls13_ticket(&self, _: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        self.tickets.lock().unwrap().pop_back()
    }
}

/// How to speak TLS with one server.
pub struct Tls {
    host: String,
    port: u16,
    name: ServerName<'static>,
    vouched: Arc<dyn Vouched>,
    /// The certificate that was good enough before, as long as this lives.
    accepted: Mutex<Option<String>>,
    /// The server turned TLS 1.2 down. That one is tried first, because many servers want every file
    /// to continue the session it belongs to. In 1.2 that works any number of times. In 1.3 it takes
    /// a ticket for each, and after a file that was sent, some servers do not give a new one.
    newer: AtomicBool,
}

/// One encrypted connection, which others can continue. Some servers insist on that, as proof that
/// both come from the same place.
pub struct Session {
    connector: TlsConnector,
    name: ServerName<'static>,
    shown: Arc<Shown>,
    pub fingerprint: String,
    /// For example "TLS 1.3".
    pub version: &'static str,
    memory: Arc<Memory>,
}

impl Tls {
    pub fn new(host: &str, port: u16, vouched: Arc<dyn Vouched>) -> Result<Self> {
        let name = ServerName::try_from(host.to_string()).map_err(|_| AppError::invalid("Encryption needs the name of the server or its address."))?;
        Ok(Self { host: host.into(), port, name, vouched, accepted: Mutex::default(), newer: AtomicBool::new(false) })
    }

    /// Whether it is worth connecting again after this.
    pub fn another_way(&self, e: &AppError) -> bool {
        e.code == Code::NoCommonAlgorithm && !self.newer.swap(true, Ordering::Relaxed)
    }

    /// Encrypts a connection, and does not return it before the certificate is settled. Without
    /// anyone to ask, only the one that was accepted before will do.
    pub async fn start(&self, stream: Stream, limit: Duration, ui: Option<&Ui>) -> Result<(Stream, Session)> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let shown = Arc::new(Shown { provider: provider.clone(), chain: Mutex::default() });
        let version = if self.newer.load(Ordering::Relaxed) { &rustls::version::TLS13 } else { &rustls::version::TLS12 };
        // Every connection has its own, because it is this very one that the others must continue.
        let memory = Arc::new(Memory { rest: ClientSessionMemoryCache::new(4), tickets: Mutex::default(), had_some: AtomicBool::new(false) });
        let mut config = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[version])
            .map_err(|e| AppError::new(Code::Internal, e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(shown.clone())
            .with_no_client_auth();
        config.resumption = Resumption::store(memory.clone());
        let connector = TlsConnector::from(Arc::new(config));
        let tls = match tokio::time::timeout(limit, connector.connect(self.name.clone(), stream)).await {
            Ok(r) => r.map_err(|e| self.explain(&e))?,
            Err(_) => return Err(AppError::new(Code::Timeout, format!("{} did not answer when encryption was to start.", self.host))),
        };
        let version = match tls.get_ref().1.protocol_version() {
            Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2",
            _ => "TLS 1.3",
        };
        let chain = shown.chain.lock().unwrap().clone();
        let print = chain.first().map(|c| fingerprint(c)).ok_or_else(|| AppError::new(Code::HostKeyRejected, format!("{} did not show a certificate.", self.host)))?;
        self.judge(chain, &print, provider, ui).await?;
        *self.accepted.lock().unwrap() = Some(print.clone());
        Ok((Box::new(tls), Session { connector, name: self.name.clone(), shown, fingerprint: print, version, memory }))
    }

    async fn judge(&self, chain: Vec<CertificateDer<'static>>, print: &str, provider: Arc<CryptoProvider>, ui: Option<&Ui>) -> Result<()> {
        if self.accepted.lock().unwrap().as_deref() == Some(print) {
            return Ok(());
        }
        let name = self.name.clone();
        // The system may look things up for this, so it does not run where it would hold up others.
        let system = tokio::task::spawn_blocking(move || {
            rustls_platform_verifier::Verifier::new(provider)?.verify_server_cert(&chain[0], &chain[1..], &name, &[], UnixTime::now())
        });
        let trouble = match system.await.map_err(|e| AppError::new(Code::Internal, e.to_string()))? {
            Ok(_) => return Ok(()),
            Err(e) => e,
        };
        if matches!(trouble, rustls::Error::InvalidCertificate(CertificateError::Revoked)) {
            return Err(AppError::new(Code::HostKeyRevoked, format!("The certificate of {} has been revoked, so Patchbay did not connect.", self.host))
                .hint("Its key may have been stolen. Ask whoever runs the server."));
        }
        let known = self.vouched.known(&self.host, self.port);
        if known.as_deref() == Some(print) {
            return Ok(());
        }
        let Some(ui) = ui else {
            return Err(AppError::new(Code::HostKeyRejected, format!("{} now shows another certificate. Connect again to look at it.", self.host)));
        };
        let q = Question::Certificate { host: self.host.clone(), port: self.port, fingerprint: print.into(), known, why: why(&trouble).into() };
        match ui.ask(q).await? {
            Answer::Trust => self.vouched.trust(&self.host, self.port, print),
            Answer::TrustOnce => Ok(()),
            _ => Err(AppError::cancelled()),
        }
    }

    fn explain(&self, e: &io::Error) -> AppError {
        use rustls::Error as E;
        match e.get_ref().and_then(|x| x.downcast_ref::<E>()) {
            Some(E::AlertReceived(_) | E::PeerIncompatible(_) | E::NoApplicationProtocol) => {
                AppError::new(Code::NoCommonAlgorithm, format!("{} only offers outdated encryption that is no longer safe.", self.host)).hint("Update the server on that machine.")
            }
            Some(E::InvalidCertificate(_)) => AppError::new(Code::HostKeyRejected, format!("The certificate of {} is made in a way that cannot be checked.", self.host)).hint("Whoever runs the server can make a new one."),
            Some(E::InvalidMessage(_)) => AppError::new(Code::NotSsh, format!("{} did not answer with TLS on port {}.", self.host, self.port)).hint("Check the port and the kind of encryption."),
            _ => AppError::new(Code::ConnectionLost, format!("{} hung up when encryption was to start.", self.host)).hint("Check the port and the kind of encryption."),
        }
    }
}

fn why(e: &rustls::Error) -> &'static str {
    use CertificateError as C;
    // macOS gives some reasons as a number only.
    let number = |n: &str| e.to_string().contains(n);
    match e {
        rustls::Error::InvalidCertificate(C::NotValidForName | C::NotValidForNameContext { .. }) => "It was made for another name.",
        rustls::Error::InvalidCertificate(C::Expired | C::ExpiredContext { .. }) => "It has expired.",
        _ if number("-67818") => "It has expired.",
        _ => "Nobody your computer trusts vouches for it.",
    }
}

impl Session {
    /// The server gave out tickets, and all of them are used.
    pub fn is_worn_out(&self) -> bool {
        self.memory.had_some.load(Ordering::Relaxed) && self.memory.tickets.lock().unwrap().is_empty()
    }

    /// Encrypts another connection to the same server.
    pub async fn go_on(&self, stream: Stream) -> io::Result<Stream> {
        self.shown.chain.lock().unwrap().clear();
        let tls = self.connector.connect(self.name.clone(), stream).await?;
        // Nothing is shown when the session is continued, which only the same server can do.
        if self.shown.chain.lock().unwrap().first().is_some_and(|c| fingerprint(c) != self.fingerprint) {
            return Err(io::Error::other(super::disk::Why("another server answered, with a different certificate".into())));
        }
        Ok(Box::new(tls))
    }
}
