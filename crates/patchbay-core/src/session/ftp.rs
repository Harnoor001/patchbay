//! FTP, plain or inside TLS: one connection to talk over, and another for every list and file.
//!
//! - Nothing is sent before the server's certificate is settled, and what should be encrypted is
//!   never sent plainly instead.
//! - The server says which port to use for a file, but not which machine. That is always the one that
//!   answered, whatever it says.
//! - A name with a line break in it would be a second command, so it is refused.
//! - A server can only do one thing at a time on one connection. One is kept for lists and small
//!   things, so that these go on while files are copied over others.

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

use super::disk::{Gone, Kind, Meta, Said, Why};
use super::files::{base, folder_of, join};
use super::listing::{self, Found};
use super::prompt::Ui;
use super::reach::{self, Place, Stream, Way};
use super::switch::Passwords;
use super::tls::{Session, Tls, Vouched};
use super::{ConnectionInfo, Stage};
use crate::error::{AppError, Code, Result};
use crate::model::{Encryption, new_id};
use crate::validate::printable;

/// How long an answer may take, and how long after a whole file has arrived.
const PATIENCE: Duration = Duration::from_secs(60);
const AFTER_A_FILE: Duration = Duration::from_secs(300);
/// Nothing has moved for this long.
const STALLED: Duration = Duration::from_secs(120);
/// After this much rest it is worth asking whether the server is still there.
const RESTED: Duration = Duration::from_secs(20);
/// Files at the same time, as long as the server allows it.
const CARRIERS: usize = 3;
const MAX_LINE: usize = 16 * 1024;
const MAX_LINES: usize = 5_000;
const MAX_LIST: usize = 64 * 1024 * 1024;

pub struct Site {
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub timeout: Duration,
    pub keepalive: Option<Duration>,
    pub encryption: Encryption,
    /// Empty for a server that lets anyone in.
    pub username: String,
}

// ---- one connection --------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn is_good(&self) -> bool {
        (200..400).contains(&self.code)
    }

    fn text(&self) -> &str {
        self.lines.last().map_or("", String::as_str)
    }

    fn good(self) -> io::Result<Self> {
        if self.is_good() { Ok(self) } else { Err(self.refusal()) }
    }

    fn refusal(&self) -> io::Error {
        match self.code {
            421 => io::Error::other(Gone),
            452 | 552 => io::Error::other(Said("No space left".into())),
            _ => io::Error::other(Said(self.text().into())),
        }
    }

    /// Whether it is about how many connections there are already. Servers have no number for that.
    fn is_crowded(&self) -> bool {
        let t = self.lines.join(" ").to_lowercase();
        !self.is_good() && (["too many", "maximum number", "connection limit", "limit reached", "already connected", "max connections"].iter().any(|w| t.contains(w)))
    }

    fn wants_encryption(&self) -> bool {
        let t = self.text().to_lowercase();
        !self.is_good() && ["encrypt", "tls", "ssl", "secure"].iter().any(|w| t.contains(w))
    }
}

/// Why something was not done: the server said no and can go on, or the connection is of no use now.
enum Halt {
    No(Reply),
    Broken(io::Error),
}

impl From<io::Error> for Halt {
    fn from(e: io::Error) -> Self {
        Self::Broken(e)
    }
}

impl From<Halt> for io::Error {
    fn from(h: Halt) -> Self {
        match h {
            Halt::No(r) => r.refusal(),
            Halt::Broken(e) => e,
        }
    }
}

fn why(s: impl Into<String>) -> io::Error {
    io::Error::other(Why(s.into()))
}

fn slow() -> io::Error {
    why("the server took too long to answer")
}

struct Line {
    wire: Stream,
    /// What has arrived and is not read yet.
    got: Vec<u8>,
    session: Option<Arc<Session>>,
    used: Instant,
    /// The server has said goodbye.
    over: bool,
    /// It knows only the older way to open a connection for data.
    old: bool,
}

impl Line {
    fn new(wire: Stream) -> Self {
        Self { wire, got: vec![], session: None, used: Instant::now(), over: false, old: false }
    }

    async fn send(&mut self, command: &str, about: &str) -> io::Result<()> {
        if about.contains(['\r', '\n', '\0']) {
            return Err(why("FTP cannot send that name"));
        }
        let line = zeroize::Zeroizing::new(if about.is_empty() { format!("{command}\r\n") } else { format!("{command} {about}\r\n") });
        let work = async {
            self.wire.write_all(line.as_bytes()).await?;
            self.wire.flush().await
        };
        tokio::time::timeout(PATIENCE, work).await.map_err(|_| slow())?.map_err(|_| io::Error::other(Gone))
    }

    async fn text_line(&mut self) -> io::Result<String> {
        let mut seen = 0;
        loop {
            if let Some(n) = self.got[seen..].iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.got.drain(..=seen + n).collect();
                return Ok(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string());
            }
            seen = self.got.len();
            if seen > MAX_LINE {
                return Err(why("the server\u{2019}s answer was not understood"));
            }
            let mut buf = [0; 4096];
            match self.wire.read(&mut buf).await {
                Ok(0) | Err(_) => return Err(io::Error::other(Gone)),
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
            }
        }
    }

    /// The next answer, which can be many lines long.
    async fn reply(&mut self, patience: Duration) -> io::Result<Reply> {
        let work = async {
            let first = self.text_line().await?;
            let code = first.get(..3).filter(|c| c.bytes().all(|b| b.is_ascii_digit())).and_then(|c| c.parse().ok()).ok_or_else(|| why("the server\u{2019}s answer was not understood"))?;
            let mut lines = vec![first.get(4..).unwrap_or_default().to_string()];
            if first.as_bytes().get(3) == Some(&b'-') {
                let end = format!("{code:03} ");
                loop {
                    let l = self.text_line().await?;
                    if l.starts_with(&end) || l == end.trim_end() {
                        lines.push(l.get(4..).unwrap_or_default().to_string());
                        break;
                    }
                    if lines.len() < MAX_LINES {
                        lines.push(l);
                    }
                }
            }
            Ok::<_, io::Error>(Reply { code, lines })
        };
        let r: Reply = tokio::time::timeout(patience, work).await.map_err(|_| slow())??;
        self.used = Instant::now();
        self.over |= r.code == 421;
        Ok(r)
    }

    async fn ask(&mut self, command: &str, about: &str) -> io::Result<Reply> {
        self.send(command, about).await?;
        self.reply(PATIENCE).await
    }

    /// The port for the next list or file.
    async fn data_port(&mut self) -> Result<u16, Halt> {
        if !self.old {
            let r = self.ask("EPSV", "").await?;
            if r.code == 229 {
                return port_of_epsv(r.text()).ok_or_else(|| Halt::Broken(why("the server\u{2019}s answer was not understood")));
            }
            self.old = true;
        }
        let r = self.ask("PASV", "").await?;
        if r.code != 227 {
            return Err(Halt::No(r));
        }
        port_of_pasv(r.text()).ok_or_else(|| Halt::Broken(why("the server\u{2019}s answer was not understood")))
    }

    /// Whether there is a file by this name. A folder has no size.
    async fn has_file(&mut self, path: &str) -> io::Result<bool> {
        Ok(self.ask("SIZE", path).await?.code == 213)
    }

    async fn rename(&mut self, from: &str, to: &str) -> io::Result<Reply> {
        let r = self.ask("RNFR", from).await?;
        if r.code != 350 { Ok(r) } else { self.ask("RNTO", to).await }
    }
}

/// `Entering Extended Passive Mode (|||6446|)`
fn port_of_epsv(text: &str) -> Option<u16> {
    let inner = text.rsplit_once('(')?.1.split_once(')')?.0;
    let mark = inner.chars().next()?;
    inner.split(mark).nth(3)?.parse().ok().filter(|p| *p > 0)
}

/// `Entering Passive Mode (192,168,1,2,25,46)`. Some servers leave out the brackets.
fn port_of_pasv(text: &str) -> Option<u16> {
    let numbers = text.split(|c: char| !(c.is_ascii_digit() || c == ',')).find(|s| s.matches(',').count() == 5)?;
    let n = numbers.split(',').map(|x| x.parse::<u8>().ok()).collect::<Option<Vec<u8>>>()?;
    Some(u16::from_be_bytes([n[4], n[5]])).filter(|p| *p > 0)
}

/// `"/a ""quoted"" folder" is the current directory`
fn quoted(text: &str) -> Option<String> {
    let inner = text.split_once('"')?.1;
    let mut out = String::new();
    let mut rest = inner.chars().peekable();
    while let Some(c) = rest.next() {
        if c == '"' && rest.next_if_eq(&'"').is_none() {
            return Some(out);
        }
        out.push(c);
    }
    None
}

// ---- the server ------------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Can {
    /// Lists made for programs.
    mlsd: bool,
    /// Setting a date, the standard way.
    mfmt: bool,
    utf8: bool,
}

/// What was in a folder a moment ago. Copying asks about every file on its own, and FTP has no exact
/// way to answer that except by listing the whole folder.
struct Seen {
    until: Instant,
    names: HashMap<String, Meta>,
}

pub struct Ftp {
    way: Way,
    site: Site,
    tls: Option<Tls>,
    address: OnceLock<IpAddr>,
    password: OnceLock<zeroize::Zeroizing<String>>,
    can: OnceLock<Can>,
    /// For lists and small things. Empty when there is none, and then the next one to come opens it.
    desk: Arc<tokio::sync::Mutex<Option<Line>>>,
    /// Who may carry a file. Fewer once the server has said that there are too many.
    seats: Arc<Semaphore>,
    spare: Mutex<Vec<Line>>,
    /// Connections for files that are open now.
    carriers: AtomicUsize,
    /// When the server last had no room for even one of those.
    full: Mutex<Option<Instant>>,
    seen: Mutex<HashMap<String, Seen>>,
    /// How far the server's clock is from UTC in lists for people.
    shift: OnceLock<i64>,
    can_chmod: AtomicBool,
    can_date: AtomicBool,
    lost: (Notify, Mutex<Option<String>>),
    /// Copies between two servers always take the lower one first, or two of them could wait for
    /// each other forever.
    pub rank: u64,
}

/// A connection that is in use. If it is dropped before `done`, it is closed, because nobody knows
/// what the server is going to say on it.
struct Busy {
    ftp: Arc<Ftp>,
    line: Option<Line>,
    desk: Option<OwnedMutexGuard<Option<Line>>>,
    /// Given back when this is dropped.
    seat: Option<OwnedSemaphorePermit>,
}

impl Busy {
    fn line(&mut self) -> &mut Line {
        self.line.as_mut().expect("it is there until done")
    }

    fn done(mut self) {
        let Some(line) = self.line.take_if(|l| !l.over) else { return };
        match &mut self.desk {
            Some(d) => **d = Some(line),
            None => self.ftp.spare.lock().unwrap().push(line),
        }
    }

    /// Keeps the connection if the server only said no.
    fn settle<T>(self, r: Result<T, Halt>) -> io::Result<T> {
        if !matches!(r, Err(Halt::Broken(_))) {
            self.done();
        }
        r.map_err(Into::into)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if self.line.is_some() && self.desk.is_none() {
            self.ftp.carriers.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

const ANONYMOUS: &str = "anonymous";

/// Signs in, and says where the user's home is.
pub async fn open(way: Way, site: Site, vouched: Arc<dyn Vouched>, ui: &Ui, passwords: &mut impl Passwords) -> Result<(Arc<Ftp>, String, ConnectionInfo)> {
    static RANK: AtomicU64 = AtomicU64::new(1);
    let tls = match site.encryption {
        Encryption::Off => None,
        _ => Some(Tls::new(&site.hostname, site.port, vouched)?),
    };
    let ftp = Ftp {
        way,
        site,
        tls,
        address: OnceLock::new(),
        password: OnceLock::new(),
        can: OnceLock::new(),
        desk: Arc::default(),
        seats: Arc::new(Semaphore::new(CARRIERS)),
        spare: Mutex::default(),
        carriers: AtomicUsize::new(0),
        full: Mutex::default(),
        seen: Mutex::default(),
        shift: OnceLock::new(),
        can_chmod: AtomicBool::new(true),
        can_date: AtomicBool::new(true),
        lost: Default::default(),
        rank: RANK.fetch_add(1, Ordering::Relaxed),
    };
    match ftp.first(ui, passwords).await {
        Ok((line, home, info)) => {
            *ftp.desk.try_lock().expect("nobody else has it yet") = Some(line);
            Ok((Arc::new(ftp), home, info))
        }
        Err(e) => {
            ftp.way.close().await;
            Err(e)
        }
    }
}

impl Ftp {
    fn place<'a>(&'a self, address: &'a str, port: u16) -> Place<'a> {
        Place { label: &self.site.label, hostname: address, port, timeout: self.site.timeout, keepalive: self.site.keepalive }
    }

    fn user(&self) -> &str {
        if self.site.username.is_empty() { ANONYMOUS } else { &self.site.username }
    }

    fn is_anonymous(&self) -> bool {
        matches!(self.user(), ANONYMOUS | "ftp")
    }

    /// Another connection to the machine that answered at first, even if its name leads to several.
    async fn reach(&self, port: u16, stage: impl FnMut(Stage)) -> Result<Stream> {
        let address = self.address.get().map_or_else(|| self.site.hostname.clone(), ToString::to_string);
        let (stream, found) = self.way.to(&self.place(&address, port), stage).await?;
        if let Some(a) = found {
            let _ = self.address.set(a);
        }
        Ok(stream)
    }

    fn says(&self, what: &str, r: &Reply) -> String {
        let said = printable(r.text(), 200);
        format!("{} {what}: the server said \u{201c}{}\u{201d}.", self.site.label, said.trim().trim_end_matches('.'))
    }

    fn crowded(&self, r: &Reply) -> AppError {
        AppError::new(Code::ChannelRefused, self.says("does not take another connection now", r)).hint("Close other programs that are connected to it, or try again later.")
    }

    /// Connects, up to where a name is asked for.
    async fn greet(&self, mut stage: impl FnMut(Stage), ui: Option<&Ui>) -> Result<Line> {
        match (self.greet_once(&mut stage, ui).await, &self.tls) {
            (Err(e), Some(tls)) if tls.another_way(&e) => self.greet_once(&mut stage, ui).await,
            (r, _) => r,
        }
    }

    async fn greet_once(&self, mut stage: impl FnMut(Stage), ui: Option<&Ui>) -> Result<Line> {
        let site = &self.site;
        let gone = |e: io::Error| AppError::new(Code::ConnectionLost, super::disk::oops(&format!("connect to {}", site.label), &e).message);
        let mut stream = self.reach(site.port, &mut stage).await?;
        let mut session = None;
        if let (Encryption::FromTheStart, Some(tls)) = (site.encryption, &self.tls) {
            stage(Stage::Verifying);
            let (s, x) = tls.start(stream, site.timeout, ui).await?;
            (stream, session) = (s, Some(Arc::new(x)));
        }
        let mut line = Line::new(stream);
        let odd = || {
            let e = AppError::new(Code::NotSsh, format!("Something answered on port {}, but it is not an FTP server.", site.port));
            if site.port == 990 && site.encryption != Encryption::FromTheStart { e.hint("Port 990 is usually encrypted from the start.") } else { e.hint("Check the port and the kind of encryption.") }
        };
        let mut hello = line.reply(site.timeout).await.map_err(|_| odd())?;
        if hello.code == 120 {
            hello = line.reply(PATIENCE).await.map_err(gone)?;
        }
        if hello.is_crowded() || hello.code == 421 {
            return Err(self.crowded(&hello));
        }
        if hello.code != 220 {
            return Err(AppError::new(Code::NotAllowed, self.says("did not let Patchbay connect", &hello)));
        }
        if let (Encryption::Tls, Some(tls)) = (site.encryption, &self.tls) {
            stage(Stage::Verifying);
            let r = line.ask("AUTH", "TLS").await.map_err(gone)?;
            if r.code != 234 {
                return Err(AppError::new(Code::NotAllowed, format!("{} does not offer encryption, so nothing was sent.", site.label))
                    .hint("If it also has SSH, use that. Without encryption, anyone on the network can read the password and the files."));
            }
            // Whatever came before encryption began could be from anyone.
            if !line.got.is_empty() {
                return Err(AppError::new(Code::HostKeyRejected, format!("{} sent something it should not have before encryption began.", site.label)));
            }
            let (s, x) = tls.start(line.wire, site.timeout, ui).await?;
            line = Line::new(s);
            session = Some(Arc::new(x));
        }
        line.session = session;
        Ok(line)
    }

    /// `Some` with what was said if the password was not accepted.
    async fn password(&self, line: &mut Line, password: &str) -> Result<Option<String>> {
        let gone = |e: io::Error| AppError::new(Code::ConnectionLost, super::disk::oops("sign in", &e).message);
        if password.chars().any(char::is_control) {
            return Err(AppError::invalid("That password has characters FTP cannot send."));
        }
        let r = line.ask("PASS", password).await.map_err(gone)?;
        match r.code {
            200..=299 => Ok(None),
            332 => Err(AppError::new(Code::AuthFailed, format!("{} asks for an account besides the password, which Patchbay cannot give.", self.site.label))),
            _ if r.is_crowded() => Err(self.crowded(&r)),
            421 => Err(AppError::new(Code::ConnectionLost, self.says("hung up while signing in", &r))),
            _ => Ok(Some(r.text().to_string())),
        }
    }

    /// Says who it is. True if the server wants a password for that.
    async fn name(&self, line: &mut Line) -> Result<bool> {
        let gone = |e: io::Error| AppError::new(Code::ConnectionLost, super::disk::oops("sign in", &e).message);
        let r = line.ask("USER", self.user()).await.map_err(gone)?;
        match r.code {
            331 => Ok(true),
            200..=299 => Ok(false),
            _ if r.is_crowded() || r.code == 421 => Err(self.crowded(&r)),
            _ if self.tls.is_none() && r.wants_encryption() => {
                Err(AppError::new(Code::NoCommonAlgorithm, format!("{} only accepts encrypted connections.", self.site.label)).hint("Edit the host and choose TLS."))
            }
            _ => Err(AppError::new(Code::AuthFailed, self.says(&format!("does not let {} in", self.user()), &r))),
        }
    }

    async fn first(&self, ui: &Ui, passwords: &mut impl Passwords) -> Result<(Line, String, ConnectionInfo)> {
        let hops = self.way.hops();
        let (mut trouble, mut ready) = (None, self.is_anonymous().then(|| crate::core::secret("anonymous@".into())));
        let mut waits = 0;
        let (mut line, by) = loop {
            let r = async {
                let mut line = self.greet(reach::stages(ui, &self.site.label, hops), Some(ui)).await?;
                reach::stages(ui, &self.site.label, hops)(Stage::Authenticating);
                let more = self.name(&mut line).await?;
                Ok::<_, AppError>((line, more))
            };
            let (mut line, more) = match r.await {
                // A window that was closed just now may still count.
                Err(e) if e.code == Code::ChannelRefused && waits < 2 => {
                    waits += 1;
                    tokio::time::sleep(Duration::from_millis(700)).await;
                    continue;
                }
                r => r?,
            };
            if !more {
                break (line, "no password");
            }
            let since = Instant::now();
            let p = match ready.take() {
                Some(p) => p,
                None => passwords.next(trouble.take()).await?,
            };
            if since.elapsed() > RESTED {
                // The server may have stopped waiting while someone was looking for the password.
                ready = Some(p);
                continue;
            }
            match self.password(&mut line, &p).await? {
                None => {
                    let _ = self.password.set(p);
                    break (line, if self.is_anonymous() { "no password" } else { "password" });
                }
                Some(_) => trouble = Some("That password was not accepted.".into()),
            }
        };
        let bad = |e: io::Error| super::disk::oops("open the files", &e);
        reach::stages(ui, &self.site.label, hops)(Stage::OpeningShell);
        self.settle(&mut line).await.map_err(bad)?;
        let r = line.ask("PWD", "").await.and_then(Reply::good).map_err(bad)?;
        let home = quoted(r.text()).filter(|h| h.starts_with('/')).ok_or_else(|| AppError::new(Code::Io, "This server names its folders in a way that Patchbay does not know."))?;
        let info = ConnectionInfo {
            hops,
            signed_in_with: by.into(),
            cipher: line.session.as_ref().map(|s| s.version.into()).unwrap_or_default(),
            host_key_fingerprint: line.session.as_ref().map(|s| s.fingerprint.clone()).unwrap_or_default(),
            address: self.address.get().map(ToString::to_string),
            ..Default::default()
        };
        Ok((line, home, info))
    }

    /// What has to be said once after signing in.
    async fn settle(&self, line: &mut Line) -> io::Result<()> {
        if line.session.is_some() {
            line.ask("PBSZ", "0").await?;
            if !line.ask("PROT", "P").await?.is_good() {
                return Err(why("the server encrypts only the sign-in, and would send the files for anyone to read"));
            }
        }
        if self.can.get().is_none() {
            let r = line.ask("FEAT", "").await?;
            let has = |name: &str| r.is_good() && r.lines.iter().any(|l| l.trim().split(' ').next().is_some_and(|w| w.eq_ignore_ascii_case(name)));
            let _ = self.can.set(Can { mlsd: has("MLST") || has("MLSD"), mfmt: has("MFMT"), utf8: has("UTF8") });
        }
        if self.can().utf8 {
            line.ask("OPTS", "UTF8 ON").await?;
        }
        // Files are sent as they are.
        line.ask("TYPE", "I").await?.good().map(drop)
    }

    fn can(&self) -> &Can {
        self.can.get_or_init(Can::default)
    }

    /// One more connection, signed in the same way.
    async fn dial(&self) -> Result<Line> {
        for again in [true, false] {
            let r = async {
                let mut line = self.greet(|_| {}, None).await?;
                if self.name(&mut line).await? {
                    let p = self.password.get().map_or("", |p| p.as_str());
                    if self.password(&mut line, p).await?.is_some() {
                        return Err(AppError::new(Code::AuthFailed, format!("{} did not accept the password again.", self.site.label)));
                    }
                }
                self.settle(&mut line).await.map_err(|e| super::disk::oops("open the files", &e))?;
                Ok(line)
            };
            match r.await {
                // It may not have noticed yet that one was just closed.
                Err(e) if e.code == Code::ChannelRefused && again => tokio::time::sleep(Duration::from_millis(600)).await,
                r => return r,
            }
        }
        unreachable!("the second time decides")
    }

    /// Whether a connection that rested can be used for one more thing.
    async fn is_alive(line: &mut Line) -> bool {
        // The server would take a whole file and only then say that it does not count.
        if line.session.as_ref().is_some_and(|s| s.is_worn_out()) {
            return false;
        }
        // Nothing should arrive between two commands. If something does, it is a goodbye.
        let mut buf = [0; 256];
        if line.got.is_empty() && !futures::poll!(pin!(line.wire.read(&mut buf))).is_pending() {
            return false;
        }
        line.used.elapsed() < RESTED || matches!(tokio::time::timeout(Duration::from_secs(10), line.ask("NOOP", "")).await, Ok(Ok(r)) if r.is_good())
    }

    /// The connection for lists and small things, opened again if the server hung up on it.
    async fn at_desk(self: &Arc<Self>) -> io::Result<Busy> {
        let mut desk = self.desk.clone().lock_owned().await;
        let mut line = desk.take();
        if let Some(l) = &mut line
            && !Self::is_alive(l).await {
                line = None;
            }
        let line = match line {
            Some(l) => l,
            None => self.dial().await.map_err(|e| {
                if matches!(e.code, Code::Unreachable | Code::Timeout | Code::Dns | Code::Refused | Code::ConnectionLost | Code::JumpFailed) {
                    self.is_lost(&e.message);
                }
                why(lower(&e.message))
            })?,
        };
        Ok(Busy { ftp: self.clone(), line: Some(line), desk: Some(desk), seat: None })
    }

    /// A connection to carry a file over.
    async fn carrier(self: &Arc<Self>) -> io::Result<Busy> {
        loop {
            let seat = self.seats.clone().acquire_owned().await.map_err(|_| io::Error::other(Gone))?;
            let free = self.spare.lock().unwrap().pop();
            if let Some(mut line) = free {
                if Self::is_alive(&mut line).await {
                    return Ok(Busy { ftp: self.clone(), line: Some(line), desk: None, seat: Some(seat) });
                }
                self.carriers.fetch_sub(1, Ordering::Relaxed);
            }
            let full = self.full.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(60));
            let dialled = if full { Err(AppError::new(Code::ChannelRefused, "")) } else { self.dial().await };
            match dialled {
                Ok(line) => {
                    self.carriers.fetch_add(1, Ordering::Relaxed);
                    return Ok(Busy { ftp: self.clone(), line: Some(line), desk: None, seat: Some(seat) });
                }
                // No more than there are now, for good. One of those will be free in a while.
                Err(e) if e.code == Code::ChannelRefused && self.carriers.load(Ordering::Relaxed) > 0 => seat.forget(),
                // Not even one more, so files and lists have to take turns.
                Err(e) if e.code == Code::ChannelRefused => {
                    if !full {
                        *self.full.lock().unwrap() = Some(Instant::now());
                    }
                    let mut busy = self.at_desk().await?;
                    busy.seat = Some(seat);
                    return Ok(busy);
                }
                Err(e) => return Err(why(lower(&e.message))),
            }
        }
    }

    // ---- lists -------------------------------------------------------------------------------

    /// Opens the connection for a list or a file and has the server begin.
    async fn begin(&self, line: &mut Line, command: &str, about: &str) -> Result<Stream, Halt> {
        let port = line.data_port().await?;
        let stream = self.reach(port, |_| {}).await.map_err(|_| Halt::Broken(why(format!("the server chose port {port} for it, which cannot be reached. A firewall may be in the way"))))?;
        line.send(command, about).await?;
        let session = line.session.clone();
        let mut word = pin!(async {
            let r = line.reply(PATIENCE).await?;
            if r.code / 100 == 1 { Ok(()) } else { Err(Halt::No(r)) }
        });
        let Some(session) = session else {
            word.await?;
            return Ok(stream);
        };
        // Some servers start encrypting before they say that they begin, and some after.
        let mut shake = pin!(tokio::time::timeout(PATIENCE, session.go_on(stream)));
        tokio::select! {
            r = &mut word => {
                r?;
                shake.await.map_err(|_| slow())?.map_err(Halt::Broken)
            }
            s = &mut shake => match s.map_err(|_| slow())? {
                Ok(s) => {
                    word.await?;
                    Ok(s)
                }
                Err(e) => match tokio::time::timeout(Duration::from_secs(3), word).await {
                    // It knows better why.
                    Ok(Err(Halt::No(r))) => Err(Halt::No(r)),
                    _ => Err(Halt::Broken(e)),
                },
            },
        }
    }

    async fn whole(&self, line: &mut Line, command: &str, about: &str) -> Result<Vec<u8>, Halt> {
        let mut stream = self.begin(line, command, about).await?;
        let (mut all, mut buf) = (vec![], vec![0; 32 * 1024]);
        while let n @ 1.. = some(&mut stream, &mut buf).await?.0 {
            all.extend_from_slice(&buf[..n]);
            if all.len() > MAX_LIST {
                return Err(Halt::Broken(why("there is too much in that folder")));
            }
        }
        leave(stream).await;
        let r = line.reply(AFTER_A_FILE).await?;
        // One server says that all went well, and in brackets that it did not.
        if r.is_good() && !r.text().contains("failed to open") { Ok(all) } else { Err(Halt::No(r)) }
    }

    /// Everything in a folder except what the links lead to.
    async fn names(&self, line: &mut Line, dir: &str, for_programs: bool) -> Result<Vec<Found>, Halt> {
        let r = line.ask("CWD", dir).await?;
        if !r.is_good() {
            return Err(Halt::No(r));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let read = |b: Vec<u8>| listing::read(&String::from_utf8_lossy(&b), for_programs, now).ok_or_else(|| Halt::No(Reply { code: 500, lines: vec!["a list that Patchbay cannot read".into()] }));
        let mut found = if for_programs {
            read(self.whole(line, "MLSD", "").await?)?
        } else {
            // Without the option many leave out names that begin with a dot. Some do not know it.
            let first = match self.whole(line, "LIST", "-a").await {
                Ok(b) => read(b)?,
                Err(Halt::No(_)) => vec![],
                Err(e) => return Err(e),
            };
            if first.is_empty() {
                match self.whole(line, "LIST", "").await {
                    Ok(b) => read(b)?,
                    Err(Halt::No(r)) if r.text().to_lowercase().contains("no files") => vec![],
                    Err(e) => return Err(e),
                }
            } else {
                first
            }
        };
        found.retain(|f| f.name != "." && f.name != "..");
        self.set_right(line, dir, &mut found).await?;
        Ok(found)
    }

    /// Moves the times in a list for people to UTC. What they are off by is found out with one file.
    async fn set_right(&self, line: &mut Line, dir: &str, found: &mut [Found]) -> io::Result<()> {
        if self.shift.get().is_none()
            && let Some((f, listed)) = found.iter().filter(|f| f.local && f.meta.kind == Kind::File).find_map(|f| Some((f, f.meta.modified?))) {
                let r = line.ask("MDTM", &join(dir, &f.name)).await?;
                if let Some(real) = listing::stamp(r.text()).filter(|_| r.code == 213) {
                    let off = i64::from(real) - i64::from(listed);
                    let zone = (off as f64 / 900.0).round() as i64 * 900;
                    // Anything else is not a time zone.
                    let _ = self.shift.set(if (off - zone).abs() <= 60 && zone.abs() <= 14 * 3600 { zone } else { 0 });
                } else {
                    let _ = self.shift.set(0);
                }
            }
        let shift = self.shift.get().copied().unwrap_or(0);
        for f in found.iter_mut().filter(|f| f.local) {
            f.meta.modified = f.meta.modified.and_then(|t| u32::try_from(i64::from(t) + shift).ok());
        }
        Ok(())
    }

    async fn list(&self, line: &mut Line, dir: &str) -> Result<Vec<(String, Meta)>, Halt> {
        let start = Instant::now();
        let found = self.names(line, dir, self.can().mlsd).await?;
        let own: HashMap<&str, Meta> = found.iter().filter(|f| !f.meta.link).map(|f| (f.name.as_str(), f.meta)).collect();
        let mut out = Vec::with_capacity(found.len());
        for f in &found {
            let mut meta = f.meta;
            if meta.link {
                let beside = f.to.as_deref().and_then(|t| own.get(t));
                meta = match beside {
                    Some(m) => Meta { link: true, ..*m },
                    // Asking takes a while for each, so in a folder full of them it stops at some point.
                    None if start.elapsed() < Duration::from_secs(8) => self.follow(line, &join(dir, &f.name)).await?,
                    None => Meta { kind: Kind::Other, size: 0, mode: None, ..meta },
                };
            }
            out.push((f.name.clone(), meta));
        }
        let mut seen = self.seen.lock().unwrap();
        if seen.len() > 200 {
            seen.clear();
        }
        // A folder that takes long to list is not listed again so soon.
        let until = Instant::now() + (start.elapsed() * 20).max(Duration::from_secs(10));
        seen.insert(key(dir), Seen { until, names: out.iter().cloned().collect() });
        Ok(out)
    }

    /// What a link leads to.
    async fn follow(&self, line: &mut Line, path: &str) -> io::Result<Meta> {
        let mut meta = Meta { kind: Kind::Other, link: true, size: 0, mode: None, modified: None, owner: None };
        if line.ask("CWD", path).await?.is_good() {
            meta.kind = Kind::Folder;
            return Ok(meta);
        }
        let r = line.ask("SIZE", path).await?;
        if let Some(size) = r.text().trim().parse().ok().filter(|_| r.code == 213) {
            (meta.kind, meta.size) = (Kind::File, size);
            let r = line.ask("MDTM", path).await?;
            meta.modified = listing::stamp(r.text()).filter(|_| r.code == 213);
        }
        Ok(meta)
    }

    // ---- what the rest of Patchbay asks for --------------------------------------------------

    pub async fn inside(self: &Arc<Self>, dir: &str) -> io::Result<Vec<(String, Meta)>> {
        let once = async || {
            let mut b = self.at_desk().await?;
            let r = self.list(b.line(), dir).await;
            b.settle(r)
        };
        match once().await {
            // The server may have hung up a moment ago. Asking twice changes nothing there.
            Err(e) if e.get_ref().is_some_and(|x| x.is::<Gone>()) => once().await,
            r => r,
        }
    }

    pub async fn look(self: &Arc<Self>, path: &str, fresh: bool) -> io::Result<Option<Meta>> {
        match self.look_once(path, fresh).await {
            Err(e) if e.get_ref().is_some_and(|x| x.is::<Gone>()) => self.look_once(path, true).await,
            r => r,
        }
    }

    async fn look_once(self: &Arc<Self>, path: &str, fresh: bool) -> io::Result<Option<Meta>> {
        let (dir, name) = (folder_of(path), base(path));
        if name.is_empty() {
            return Ok(Some(Meta { kind: Kind::Folder, link: false, size: 0, mode: None, modified: None, owner: None }));
        }
        let known = {
            let seen = self.seen.lock().unwrap();
            seen.get(dir).filter(|s| !fresh && s.until > Instant::now()).map(|s| s.names.get(name).copied())
        };
        let mut b = match known {
            Some(Some(m)) => return Ok(Some(m)),
            known => {
                let mut b = self.at_desk().await?;
                // It was not there a moment ago. This settles whether that is still so.
                if known.is_some() && !b.line().has_file(path).await? && !b.line().ask("CWD", path).await?.is_good() {
                    b.done();
                    return Ok(None);
                }
                b
            }
        };
        let list = self.list(b.line(), if dir.is_empty() { "/" } else { dir }).await;
        let mut found = match list {
            Ok(all) => all.into_iter().find(|(n, _)| n == name).map(|(_, m)| m),
            Err(Halt::No(_)) => None,
            Err(e) => return Err(e.into()),
        };
        if found.is_none() {
            // In a folder that may not be listed, or by a name that differs in big and small letters.
            let m = self.follow(b.line(), path).await?;
            found = (m.kind != Kind::Other).then_some(Meta { link: false, ..m });
        }
        b.done();
        Ok(found)
    }

    pub async fn real(self: &Arc<Self>, path: &str) -> io::Result<String> {
        match self.real_once(path).await {
            Err(e) if e.get_ref().is_some_and(|x| x.is::<Gone>()) => self.real_once(path).await,
            r => r,
        }
    }

    async fn real_once(self: &Arc<Self>, path: &str) -> io::Result<String> {
        let mut path = path.to_string();
        for _ in 0..10 {
            let mut b = self.at_desk().await?;
            let l = b.line();
            let r = l.ask("CWD", &path).await?;
            if r.is_good() {
                let r = l.ask("PWD", "").await?;
                b.done();
                return Ok(quoted(r.good()?.text()).filter(|p| p.starts_with('/')).unwrap_or(path));
            }
            // Only lists for people say where a link to a file leads.
            let dir = match folder_of(&path) { "" => "/", d => d }.to_string();
            let list = self.names(l, &dir, false).await;
            let found = b.settle(list)?.into_iter().find(|f| f.name == base(&path));
            match found {
                None => return Err(r.refusal()),
                Some(f) if f.meta.kind == Kind::Folder => return Err(r.refusal()),
                Some(Found { to: Some(to), .. }) => path = if to.starts_with('/') { to } else { join(&dir, &to) },
                Some(f) if f.meta.link => return Err(why("the server does not say where that link leads")),
                Some(_) => return Ok(path),
            }
        }
        Err(why("the links there lead in a circle"))
    }

    /// One command that is about one name.
    async fn order(self: &Arc<Self>, command: &str, path: &str) -> io::Result<()> {
        let mut b = self.at_desk().await?;
        let r = b.line().ask(command, path).await?;
        b.done();
        r.good().map(drop)
    }

    pub async fn make_folder(self: &Arc<Self>, path: &str) -> io::Result<()> {
        self.order("MKD", path).await?;
        self.note(path, Some(Meta { kind: Kind::Folder, link: false, size: 0, mode: None, modified: None, owner: None }));
        Ok(())
    }

    pub async fn remove_file(self: &Arc<Self>, path: &str) -> io::Result<()> {
        self.order("DELE", path).await?;
        self.note(path, None);
        Ok(())
    }

    pub async fn remove_folder(self: &Arc<Self>, path: &str) -> io::Result<()> {
        if let Err(e) = self.order("RMD", path).await {
            // One server leaves links that lead nowhere out of its lists for programs, so nobody
            // knew that they had to go first.
            let mut b = self.at_desk().await?;
            let list = self.names(b.line(), path, false).await;
            let links: Vec<_> = b.settle(list).unwrap_or_default().into_iter().filter(|f| f.meta.link).collect();
            if links.is_empty() {
                return Err(e);
            }
            for f in links {
                self.order("DELE", &join(path, &f.name)).await?;
            }
            self.order("RMD", path).await?;
        }
        self.note(path, None);
        Ok(())
    }

    pub async fn rename(self: &Arc<Self>, from: &str, to: &str) -> io::Result<()> {
        let mut b = self.at_desk().await?;
        let l = b.line();
        let mut r = l.rename(from, to).await?;
        if !r.is_good() && l.has_file(to).await? {
            // Some servers will not put a file in place of another. The old one is only moved aside
            // until the new one is there, so that nothing is lost if that goes wrong.
            let aside = format!("{}/.{}.patchbay-old", folder_of(to), &new_id()[..8]);
            if l.rename(to, &aside).await?.is_good() {
                r = l.rename(from, to).await?;
                if r.is_good() { l.ask("DELE", &aside).await? } else { l.rename(&aside, to).await? };
            }
        }
        b.done();
        r.good()?;
        let mut seen = self.seen.lock().unwrap();
        // A folder takes everything in it along.
        let below = join(from, "");
        seen.retain(|dir, _| dir != from && !dir.starts_with(&below));
        let meta = seen.get_mut(folder_of(from)).and_then(|s| s.names.remove(base(from)));
        match (seen.get_mut(folder_of(to)), meta) {
            (Some(s), Some(m)) => drop(s.names.insert(base(to).into(), m)),
            _ => drop(seen.remove(folder_of(to))),
        }
        Ok(())
    }

    pub async fn read(self: &Arc<Self>, path: &str) -> io::Result<Fetch> {
        let mut b = self.carrier().await?;
        let work = async {
            let l = b.line();
            let r = l.ask("SIZE", path).await?;
            let size = r.text().trim().parse().ok().filter(|_| r.code == 213);
            let r = l.ask("MDTM", path).await?;
            let dated = listing::stamp(r.text()).filter(|_| r.code == 213);
            Ok((self.begin(l, "RETR", path).await?, size, dated))
        };
        match work.await {
            Ok((stream, size, dated)) => Ok(Fetch { busy: Some(b), stream: Some(stream), size, dated, got: 0 }),
            Err(e) => b.settle(Err(e)),
        }
    }

    pub async fn write(self: &Arc<Self>, path: &str) -> io::Result<Store> {
        let mut b = self.carrier().await?;
        match self.begin(b.line(), "STOR", path).await {
            Ok(stream) => Ok(Store { busy: b, stream, path: path.into(), sent: 0 }),
            Err(e) => b.settle(Err(e)),
        }
    }

    pub async fn stamp(self: &Arc<Self>, path: &str, mode: Option<u32>, modified: Option<u32>) {
        let mode = mode.filter(|_| self.can_chmod.load(Ordering::Relaxed));
        let modified = modified.filter(|_| self.can_date.load(Ordering::Relaxed));
        if mode.is_none() && modified.is_none() {
            return;
        }
        let work = async {
            let mut b = self.at_desk().await?;
            let l = b.line();
            if let Some(m) = mode {
                let good = l.ask("SITE CHMOD", &format!("{:o} {path}", m & 0o7777)).await?.is_good();
                self.can_chmod.store(good, Ordering::Relaxed);
            }
            if let Some(t) = modified {
                // The second one is what some did before there was a standard for it.
                let command = if self.can().mfmt { "MFMT" } else { "MDTM" };
                let good = l.ask(command, &format!("{} {path}", listing::stamped(t))).await?.is_good();
                self.can_date.store(good, Ordering::Relaxed);
            }
            b.done();
            Ok::<_, io::Error>(())
        };
        if work.await.is_ok()
            && let Some(m) = self.seen.lock().unwrap().get_mut(folder_of(path)).and_then(|s| s.names.get_mut(base(path))) {
                (m.mode, m.modified) = (mode.or(m.mode), modified.or(m.modified));
            }
    }

    /// Keeps what is known about a folder up to date with what was just done to it.
    fn note(&self, path: &str, meta: Option<Meta>) {
        let mut seen = self.seen.lock().unwrap();
        if meta.is_none() {
            seen.remove(path);
        }
        if let Some(s) = seen.get_mut(folder_of(path)) {
            match meta {
                Some(m) => s.names.insert(base(path).into(), m),
                None => s.names.remove(base(path)),
            };
        }
    }

    // ---- the end -----------------------------------------------------------------------------

    fn is_lost(&self, reason: &str) {
        self.lost.1.lock().unwrap().get_or_insert_with(|| reason.into());
        self.lost.0.notify_one();
    }

    /// Finishes when the server cannot be reached any more, and says why. That it hangs up after a
    /// while without work is normal, and the next piece of work connects again.
    pub async fn ended(&self) -> String {
        let watch = async {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let Ok(mut desk) = self.desk.try_lock() else { continue };
                let Some(line) = desk.as_mut() else { continue };
                match tokio::time::timeout(PATIENCE, line.ask("NOOP", "")).await {
                    Ok(Ok(r)) if !line.over => drop(r),
                    Ok(_) => *desk = None,
                    Err(_) => {
                        *desk = None;
                        return "The server does not answer any more.".to_string();
                    }
                }
            }
        };
        tokio::select! {
            why = self.way.ended() => why,
            why = watch => why,
            () = self.lost.0.notified() => self.lost.1.lock().unwrap().clone().unwrap_or_default(),
        }
    }

    pub async fn close(&self) {
        let mut lines = std::mem::take(&mut *self.spare.lock().unwrap());
        if let Ok(mut d) = self.desk.try_lock() {
            lines.extend(d.take());
        }
        futures::future::join_all(lines.iter_mut().map(|l| tokio::time::timeout(Duration::from_millis(500), l.ask("QUIT", "")))).await;
        self.way.close().await;
    }
}

fn key(dir: &str) -> String {
    // The same way `folder_of` writes it.
    dir.trim_end_matches('/').to_string()
}

/// To go after a colon.
fn lower(s: &str) -> String {
    s.trim_end_matches('.').to_string()
}

/// Some of what arrives, and at the end whether the other side ended it properly.
async fn some(stream: &mut Stream, buf: &mut [u8]) -> io::Result<(usize, bool)> {
    match tokio::time::timeout(STALLED, stream.read(buf)).await {
        Err(_) => Err(why("nothing arrived for two minutes")),
        Ok(Ok(n)) => Ok((n, true)),
        // Many servers just hang up. Whether it was all there is found out in another way.
        Ok(Err(e)) if e.kind() == io::ErrorKind::UnexpectedEof => Ok((0, false)),
        Ok(Err(_)) => Err(io::Error::other(Gone)),
    }
}

/// Ends a connection for data. Closing it while something is still arriving would tell the server
/// that it failed. The last things to arrive are also what lets the next one continue this session.
async fn leave(mut stream: Stream) {
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        let _ = stream.shutdown().await;
        let mut buf = [0; 1024];
        while let Ok(1..) = stream.read(&mut buf).await {}
    })
    .await;
}

/// A file on its way here.
pub struct Fetch {
    busy: Option<Busy>,
    stream: Option<Stream>,
    size: Option<u64>,
    /// When it was last changed, to the second.
    pub dated: Option<u32>,
    got: u64,
}

impl Fetch {
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(stream) = &mut self.stream else { return Ok(0) };
        let (n, _) = some(stream, buf).await?;
        self.got += n as u64;
        if n > 0 {
            return Ok(n);
        }
        if let Some(s) = self.stream.take() {
            leave(s).await;
        }
        let Some(mut b) = self.busy.take() else { return Ok(0) };
        let r = b.line().reply(AFTER_A_FILE).await?;
        b.done();
        r.good()?;
        match self.size {
            Some(size) if self.got < size => Err(why(format!("only {} of {size} bytes arrived", self.got))),
            _ => Ok(0),
        }
    }
}

/// A file on its way to the server.
pub struct Store {
    busy: Busy,
    stream: Stream,
    path: String,
    sent: u64,
}

impl Store {
    pub async fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        let r = tokio::time::timeout(STALLED, self.stream.write_all(buf)).await.map_err(|_| why("nothing moved for two minutes"))?;
        if r.is_err() {
            // It hung up in the middle, and may say why.
            return Err(match self.busy.line().reply(Duration::from_secs(3)).await {
                Ok(r) if !r.is_good() => r.refusal(),
                _ => io::Error::other(Gone),
            });
        }
        self.sent += buf.len() as u64;
        Ok(())
    }

    pub async fn finish(mut self) -> io::Result<()> {
        let flushed = tokio::time::timeout(STALLED, self.stream.flush()).await;
        leave(self.stream).await;
        let l = self.busy.line();
        let r = l.reply(AFTER_A_FILE).await?;
        if !r.is_good() {
            self.busy.done();
            return Err(r.refusal());
        }
        if !matches!(flushed, Ok(Ok(()))) {
            return Err(io::Error::other(Gone));
        }
        let r = l.ask("SIZE", &self.path).await?;
        let there = r.text().trim().parse::<u64>().ok().filter(|_| r.code == 213);
        let ftp = self.busy.ftp.clone();
        self.busy.done();
        if there.is_some_and(|n| n != self.sent) {
            return Err(why("not all of it arrived"));
        }
        ftp.note(&self.path, Some(Meta { kind: Kind::File, link: false, size: self.sent, mode: None, modified: None, owner: None }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_taken_apart() {
        assert_eq!(port_of_epsv("Entering Extended Passive Mode (|||2316|)"), Some(2316));
        assert_eq!(port_of_epsv("ok (!!!9!)."), Some(9));
        for bad in ["", "(|||0|)", "(|||70000|)", "(||)", "()", "|||1|"] {
            assert_eq!(port_of_epsv(bad), None, "{bad}");
        }
        assert_eq!(port_of_pasv("Entering Passive Mode (192,168,1,2,25,46)."), Some(25 * 256 + 46));
        assert_eq!(port_of_pasv("=10,0,0,1,0,21"), Some(21));
        for bad in ["", "(1,2,3,4,5)", "(1,2,3,4,256,1)", "(1,2,3,4,0,0)", "(1,2,3,4,5,6,7)"] {
            assert_eq!(port_of_pasv(bad), None, "{bad}");
        }
        assert_eq!(quoted("\"/a \"\"b\"\" c\" is the current directory").as_deref(), Some("/a \"b\" c"));
        assert_eq!((quoted("\"/\"").as_deref(), quoted("\"/a"), quoted("/a")), (Some("/"), None, None));
    }

    fn reply(code: u16, text: &str) -> Reply {
        Reply { code, lines: vec![text.into()] }
    }

    #[test]
    fn refusals_are_told_apart() {
        assert!(reply(530, "Sorry, the maximum number of clients (2) from your host are already connected.").is_crowded());
        assert!(reply(421, "There are too many connections from your internet address.").is_crowded());
        assert!(!reply(530, "Login incorrect.").is_crowded() && !reply(230, "too many good things").is_crowded());
        assert!(reply(530, "Non-anonymous sessions must use encryption.").wants_encryption());
        let said = |r: Reply| super::super::disk::oops("do it", &r.refusal());
        assert_eq!(said(reply(550, "/x: Permission denied")).message, "Could not do it: the server did not give permission.");
        assert!(said(reply(552, "Quota exceeded")).message.contains("disk is full"));
        assert_eq!(said(reply(421, "Timeout.")).code, Code::ConnectionLost);
    }

    /// Someone on the other end who says exactly this.
    async fn hears(text: &'static [u8]) -> io::Result<Reply> {
        let (ours, mut theirs) = tokio::io::duplex(64 * 1024);
        theirs.write_all(text).await.unwrap();
        drop(theirs);
        Line::new(Box::new(ours)).reply(Duration::from_secs(5)).await
    }

    #[tokio::test]
    async fn long_answers_end_where_they_should() {
        let r = hears(b"211-Features:\r\n UTF8\r\n211 is not the end of 2110\r\nrest").await.unwrap();
        assert_eq!((r.code, r.lines.len(), r.text()), (211, 3, "is not the end of 2110"));
        let r = hears(b"230-Welcome\r\n230-again\n99 bottles\r\n230 Done.\r\n").await.unwrap();
        assert_eq!((r.lines.len(), r.text()), (4, "Done."));
        assert_eq!(hears(b"200\r\n").await.unwrap().code, 200);
        for bad in [&b"SSH-2.0-OpenSSH_9.2\r\n"[..], b"", b"220-never ends\r\n", b"\xff\xfb\x01\r\n", b"22"] {
            assert!(hears(bad).await.is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_name_cannot_be_another_command() {
        let (ours, mut theirs) = tokio::io::duplex(1024);
        let mut line = Line::new(Box::new(ours));
        for bad in ["/a\r\nDELE /b", "/a\nb", "/a\0"] {
            assert!(line.send("SIZE", bad).await.is_err());
        }
        line.send("SIZE", "/é x").await.unwrap();
        drop(line);
        let mut sent = String::new();
        theirs.read_to_string(&mut sent).await.unwrap();
        assert_eq!(sent, "SIZE /é x\r\n", "nothing of the others went out");
    }
}
