//! Programs with windows that run on the server and show up here, through X11.
//!
//! The server is given a made-up password for the display. When a program connects, that password is
//! checked and swapped for the real one, so the real one never leaves this computer.

use std::path::PathBuf;
use std::time::Duration;

use russh::client::Msg;
use russh::Channel;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

pub const PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
/// A program says who it is right away. One that does not is let go.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    #[cfg(unix)]
    Socket(PathBuf),
    /// Another program's display on this computer, such as one from a different ssh.
    Port(u16),
}

/// The screen that programs are shown on.
#[derive(Clone)]
pub struct Display {
    place: Place,
    number: String,
    authority: Option<PathBuf>,
}

impl Display {
    /// From a value such as `/private/tmp/com.apple.launchd.x/org.xquartz:0`, `:0` or `localhost:10.0`.
    /// A display on another computer is not used, because the way there would not be encrypted.
    pub fn parse(value: &str, authority: Option<PathBuf>) -> Option<Self> {
        let (host, rest) = value.rsplit_once(':')?;
        let number = rest.split('.').next()?;
        let n: u16 = number.parse().ok()?;
        let place = match host {
            #[cfg(unix)]
            _ if host.starts_with('/') => {
                // The socket is named after the whole value, but some versions leave the number out.
                let whole = PathBuf::from(format!("{host}:{number}"));
                Place::Socket(if whole.exists() { whole } else { host.into() })
            }
            #[cfg(unix)]
            "" | "unix" => Place::Socket(format!("/tmp/.X11-unix/X{n}").into()),
            // X servers for Windows have no sockets, so there the short form means a port as well.
            #[cfg(windows)]
            "" => Place::Port(n.checked_add(6000)?),
            "localhost" | "127.0.0.1" => Place::Port(n.checked_add(6000)?),
            _ => return None,
        };
        Some(Self { place, number: number.into(), authority })
    }

    pub fn from_env() -> Option<Self> {
        let authority = std::env::var_os("XAUTHORITY").map(PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".Xauthority")));
        match std::env::var("DISPLAY") {
            Ok(v) => Self::parse(&v, authority),
            // Those for Windows do not set it. They are the first display unless told otherwise.
            Err(_) if cfg!(windows) => {
                let first = std::net::SocketAddr::from(([127, 0, 0, 1], 6000));
                std::net::TcpStream::connect_timeout(&first, Duration::from_millis(300)).ok()?;
                Self::parse("localhost:0", authority)
            }
            Err(_) => None,
        }
    }

    fn cookie(&self) -> Option<Vec<u8>> {
        cookie(&std::fs::read(self.authority.as_deref()?).ok()?, &self.number)
    }
}

/// Finds the password for a display in an Xauthority file: a list of family, address, number, name
/// and data, each after the first led by its length in two bytes.
fn cookie(file: &[u8], number: &str) -> Option<Vec<u8>> {
    const LOCAL: u16 = 256;
    const ANY: u16 = 65535;
    let mut rest = file;
    let mut found = None;
    let mut take = |n: usize| -> Option<&[u8]> {
        let (a, b) = rest.split_at_checked(n)?;
        rest = b;
        Some(a)
    };
    loop {
        let Some(family) = take(2).map(|b| u16::from_be_bytes([b[0], b[1]])) else { return found };
        let mut field = || {
            let n = take(2)?;
            take(u16::from_be_bytes([n[0], n[1]]) as usize)
        };
        let (_address, display, name, data) = (field()?, field()?, field()?, field()?);
        if (family == LOCAL || family == ANY) && name == PROTOCOL.as_bytes() && (display.is_empty() || display == number.as_bytes()) {
            found.get_or_insert_with(|| data.to_vec());
        }
    }
}

/// What one connection needs to show windows: the display, and the password made up for this server.
#[derive(Clone)]
pub struct Forward {
    display: Display,
    made_up: [u8; 16],
}

impl Forward {
    pub fn new(display: Display) -> Self {
        Self { display, made_up: *uuid::Uuid::new_v4().as_bytes() }
    }

    pub fn cookie_hex(&self) -> String {
        self.made_up.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Joins a program on the server to the display.
    pub async fn show(self, channel: Channel<Msg>) {
        let mut program = channel.into_stream();
        let hello = async {
            let mut b = vec![0; 12];
            program.read_exact(&mut b).await.ok()?;
            let number = |at: usize, b: &[u8]| {
                let two = [b[at], b[at + 1]];
                match b[0] {
                    b'l' => Some(u16::from_le_bytes(two)),
                    b'B' => Some(u16::from_be_bytes(two)),
                    _ => None,
                }
            };
            let (name, data) = (number(6, &b)? as usize, number(8, &b)? as usize);
            if name > 256 || data > 256 {
                return None;
            }
            let mut rest = vec![0; padded(name) + padded(data)];
            program.read_exact(&mut rest).await.ok()?;
            let right = rest[..name] == *PROTOCOL.as_bytes() && same(&rest[padded(name)..padded(name) + data], &self.made_up);
            right.then_some(b)
        };
        let Ok(Some(head)) = tokio::time::timeout(PATIENCE, hello).await else { return };
        let hello = greeting(&head, self.display.cookie());
        match &self.display.place {
            #[cfg(unix)]
            Place::Socket(p) => join(UnixStream::connect(p).await, program, &hello).await,
            Place::Port(n) => join(TcpStream::connect(("127.0.0.1", *n)).await, program, &hello).await,
        }
    }
}

/// Takes the same time wherever the difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

const fn padded(n: usize) -> usize {
    n.next_multiple_of(4)
}

/// The program's first message again, with the display's own password in it.
fn greeting(head: &[u8], cookie: Option<Vec<u8>>) -> Vec<u8> {
    let two = |n: usize| if head[0] == b'l' { (n as u16).to_le_bytes() } else { (n as u16).to_be_bytes() };
    let (name, data) = cookie.map_or((&b""[..], vec![]), |c| (PROTOCOL.as_bytes(), c));
    let mut out = head[..6].to_vec();
    out.extend(two(name.len()));
    out.extend(two(data.len()));
    out.extend([0, 0]);
    for part in [name, &data] {
        out.extend(part);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

async fn join<A, B>(display: std::io::Result<A>, mut program: B, hello: &[u8])
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let Ok(mut display) = display else { return };
    if display.write_all(hello).await.is_ok() {
        let _ = tokio::io::copy_bidirectional(&mut display, &mut program).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(family: u16, address: &str, display: &str, name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = family.to_be_bytes().to_vec();
        for f in [address.as_bytes(), display.as_bytes(), name.as_bytes(), data] {
            out.extend((f.len() as u16).to_be_bytes());
            out.extend(f);
        }
        out
    }

    #[test]
    fn displays_and_their_passwords() {
        let at = |v: &str| Display::parse(v, None).map(|d| (d.place, d.number));
        #[cfg(windows)]
        assert_eq!(at(":1.0"), Some((Place::Port(6001), "1".into())));
        #[cfg(unix)]
        assert_eq!(at(":0"), Some((Place::Socket("/tmp/.X11-unix/X0".into()), "0".into())));
        #[cfg(unix)]
        assert_eq!(at("unix:3.1"), Some((Place::Socket("/tmp/.X11-unix/X3".into()), "3".into())));
        assert_eq!(at("localhost:10.0"), Some((Place::Port(6010), "10".into())));
        #[cfg(unix)]
        assert_eq!(at("/nowhere/org.xquartz:0"), Some((Place::Socket("/nowhere/org.xquartz".into()), "0".into())));
        for bad in ["", "0", ":", ":x", "other.example.org:0", "localhost:60000"] {
            assert_eq!(at(bad), None, "{bad}");
        }

        let file = [
            entry(0, "\u{1}\u{2}\u{3}\u{4}", "0", PROTOCOL, b"for another computer"),
            entry(256, "mac.local", "1", PROTOCOL, b"display one"),
            entry(256, "mac.local", "0", "XDM-AUTHORIZATION-1", b"another kind"),
            entry(256, "mac.local", "0", PROTOCOL, b"the right one..."),
            entry(256, "mac.local", "0", PROTOCOL, b"an older one"),
        ]
        .concat();
        assert_eq!(cookie(&file, "0").unwrap(), b"the right one...");
        assert_eq!(cookie(&file, "1").unwrap(), b"display one");
        assert_eq!(cookie(&file, "2"), None);
        assert_eq!(cookie(&file[..file.len() - 3], "0"), None, "half a file is not trusted");
        assert_eq!(cookie(b"", "0"), None);
    }

    #[test]
    fn the_greeting_keeps_the_byte_order() {
        let head = [b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
        let g = greeting(&head, Some(vec![7; 16]));
        assert_eq!(g.len(), 12 + 20 + 16);
        assert_eq!(&g[6..10], &[18, 0, 16, 0]);
        assert_eq!(&g[12..30], PROTOCOL.as_bytes());
        assert_eq!(&g[32..], &[7; 16]);
        let big = [b'B', 0, 0, 11, 0, 0, 0, 18, 0, 16, 0, 0];
        assert_eq!(&greeting(&big, Some(vec![7; 16]))[6..10], &[0, 18, 0, 16]);
        assert_eq!(greeting(&head, None), [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
