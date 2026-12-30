//! Port forwarding: local, remote, and a SOCKS proxy. The listening end is always on the
//! loopback address, so nothing is opened to other computers.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use russh::client::{ChannelOpenHandle, Msg};
use russh::{Channel, ChannelOpenFailure};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
use super::shell::End;
use super::{Event, Sink};
use crate::error::{AppError, Code, Result};
use crate::model::{Forward, ForwardKind};
use crate::validate::printable;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Connections passing through now, and since it started.
    pub open: usize,
    pub total: usize,
    /// Why the last connection did not get through.
    pub problem: Option<String>,
}

/// Counts the connections of one forward and tells the UI.
#[derive(Clone)]
struct Meter {
    status: Arc<Mutex<Status>>,
    sink: Arc<dyn Sink>,
}

impl Meter {
    fn change(&self, f: impl FnOnce(&mut Status)) {
        let mut s = self.status.lock().unwrap();
        f(&mut s);
        let status = s.clone();
        drop(s);
        self.sink.event(Event::Forward { status });
    }

    async fn carry(&self, mut a: impl AsyncRead + AsyncWrite + Unpin, mut b: impl AsyncRead + AsyncWrite + Unpin, stop: &CancellationToken) {
        self.change(|s| {
            s.open += 1;
            s.total += 1;
            s.problem = None;
        });
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
            () = stop.cancelled() => {}
        }
        self.change(|s| s.open -= 1);
    }

    fn problem(&self, why: String) {
        self.change(|s| s.problem = Some(why));
    }
}

/// Where connections to a port on the server end up on this side.
#[derive(Clone)]
pub struct Target {
    host: String,
    port: u16,
    meter: Meter,
    stop: CancellationToken,
}

impl Target {
    pub async fn receive(self, channel: Channel<Msg>, reply: ChannelOpenHandle) {
        match dial(&self.host, self.port).await {
            Ok(tcp) => {
                reply.accept().await;
                self.meter.carry(tcp, channel.into_stream(), &self.stop).await;
            }
            Err(_) => {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                self.meter.problem(format!("Nothing answered at {}:{} on this side.", self.host, self.port));
            }
        }
    }
}

async fn dial(host: &str, port: u16) -> std::io::Result<TcpStream> {
    tokio::time::timeout(Duration::from_secs(10), TcpStream::connect((host, port))).await.map_err(|_| std::io::ErrorKind::TimedOut)?
}

/// Both loopback addresses, because a browser may try either for `localhost`.
async fn listen(port: u16) -> Result<(TcpListener, Option<TcpListener>)> {
    let v4 = TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => {
            AppError::new(Code::Conflict, format!("Port {port} on this computer is already in use.")).hint("Choose another port, or stop the program that uses it.")
        }
        std::io::ErrorKind::PermissionDenied => {
            AppError::new(Code::Io, format!("This computer does not let apps listen on port {port}.")).hint("Choose a port above 1023.")
        }
        _ => AppError::io(&format!("listen on port {port}"), &e),
    })?;
    Ok((v4, TcpListener::bind(("::1", port)).await.ok()))
}

async fn next(v4: &TcpListener, v6: Option<&TcpListener>) -> std::io::Result<TcpStream> {
    match v6 {
        Some(v6) => tokio::select! { r = v4.accept() => r, r = v6.accept() => r },
        None => v4.accept().await,
    }
    .map(|(s, _)| s)
}

fn blocked(e: &russh::Error, host: &str, port: u16) -> String {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => "The server does not allow port forwarding.".into(),
        russh::Error::ChannelOpenFailure(_) => format!("Nothing answered at {host}:{port} on the server\u{2019}s side."),
        _ => "The connection to the server was lost.".into(),
    }
}

/// Keeps one forward open until it is stopped or the connection ends.
pub async fn run(conn: &Arc<Connection>, f: &Forward, stop: &CancellationToken, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let meter = Meter { status: Arc::default(), sink: sink.clone() };
    // Ends the connections of this forward with it, even when a terminal keeps the link open.
    let inner = stop.child_token();
    let _guard = inner.clone().drop_guard();
    if f.kind == ForwardKind::Remote {
        let port = u32::from(f.listen_port);
        let target = Target { host: f.target_host.clone(), port: f.target_port, meter, stop: inner };
        conn.send_remote_port(port, Some(target));
        if conn.target().tcpip_forward("localhost", port).await.is_err() {
            conn.send_remote_port(port, None);
            return Err(AppError::new(Code::Refused, format!("The server did not open port {port}."))
                .hint("The port may be in use there, or the server may not allow port forwarding. Ports below 1024 need the root user."));
        }
        ready();
        let end = tokio::select! {
            why = conn.ended() => End::Lost(why),
            () = stop.cancelled() => End::ByUser,
        };
        conn.send_remote_port(port, None);
        if matches!(end, End::ByUser) {
            let _ = tokio::time::timeout(Duration::from_secs(2), conn.target().cancel_tcpip_forward("localhost", port)).await;
        }
        return Ok(end);
    }

    let (v4, v6) = listen(f.listen_port).await?;
    ready();
    loop {
        let tcp = tokio::select! {
            r = next(&v4, v6.as_ref()) => match r {
                Ok(s) => s,
                Err(_) => {
                    // Out of file handles, most likely. Trying again at once would spin.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            },
            why = conn.ended() => return Ok(End::Lost(why)),
            () = stop.cancelled() => return Ok(End::ByUser),
        };
        let (conn, meter, f, inner) = (conn.clone(), meter.clone(), f.clone(), inner.clone());
        tokio::spawn(async move {
            let _ = tcp.set_nodelay(true);
            let work = async {
                if f.kind == ForwardKind::Dynamic { socks(&conn, tcp, &meter, &inner).await } else { local(&conn, tcp, &f, &meter, &inner).await }
            };
            tokio::select! {
                () = work => {}
                () = inner.cancelled() => {}
            }
        });
    }
}

async fn local(conn: &Connection, tcp: TcpStream, f: &Forward, meter: &Meter, stop: &CancellationToken) {
    match conn.target().channel_open_direct_tcpip(f.target_host.clone(), f.target_port.into(), "127.0.0.1", 0).await {
        Ok(ch) => meter.carry(tcp, ch.into_stream(), stop).await,
        Err(e) => meter.problem(blocked(&e, &f.target_host, f.target_port)),
    }
}

/// SOCKS 5 with no sign-in, which is what browsers and curl use. Only outgoing connections.
async fn socks(conn: &Connection, mut tcp: TcpStream, meter: &Meter, stop: &CancellationToken) {
    let asked = tokio::time::timeout(Duration::from_secs(15), greet(&mut tcp)).await;
    let Ok(Ok((host, port))) = asked else { return };
    let reply = |code: u8| [5, code, 0, 1, 0, 0, 0, 0, 0, 0];
    match conn.target().channel_open_direct_tcpip(host.clone(), port.into(), "127.0.0.1", 0).await {
        Ok(ch) => {
            if tcp.write_all(&reply(0)).await.is_ok() {
                meter.carry(tcp, ch.into_stream(), stop).await;
            }
        }
        Err(e) => {
            let _ = tcp.write_all(&reply(5)).await;
            meter.problem(blocked(&e, &printable(&host, 100), port));
        }
    }
}

async fn greet<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> std::io::Result<(String, u16)> {
    let no = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut two = [0u8; 2];
    s.read_exact(&mut two).await?;
    if two[0] != 5 {
        return Err(no());
    }
    let mut methods = vec![0u8; two[1].into()];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(no());
    }
    s.write_all(&[5, 0]).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[..2] != [5, 1] {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(no());
    }
    let host = match head[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let n = s.read_u8().await?;
            let mut a = vec![0u8; n.into()];
            s.read_exact(&mut a).await?;
            // The server looks this name up, so names that exist only there work.
            String::from_utf8(a).ok().filter(|h| !h.is_empty() && !h.chars().any(|c| c.is_control() || c.is_whitespace())).ok_or_else(no)?
        }
        _ => return Err(no()),
    };
    Ok((host, s.read_u16().await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(bytes: &[u8]) -> (std::io::Result<(String, u16)>, Vec<u8>) {
        let (mut us, mut them) = tokio::io::duplex(1024);
        them.write_all(bytes).await.unwrap();
        them.shutdown().await.unwrap();
        let r = greet(&mut us).await;
        drop(us);
        let mut said = vec![];
        them.read_to_end(&mut said).await.unwrap();
        (r, said)
    }

    #[tokio::test]
    async fn socks_requests() {
        let (r, said) = ask(&[5, 1, 0, 5, 1, 0, 3, 4, b'h', b'o', b's', b't', 0x1f, 0x90]).await;
        assert_eq!(r.unwrap(), ("host".to_string(), 8080));
        assert_eq!(said, [5, 0]);
        assert_eq!(ask(&[5, 2, 2, 0, 5, 1, 0, 1, 10, 0, 0, 1, 0, 80]).await.0.unwrap(), ("10.0.0.1".to_string(), 80));
        assert_eq!(ask(&[&[5, 1, 0, 5, 1, 0, 4][..], &[0; 15], &[1, 0, 22]].concat()).await.0.unwrap(), ("::1".to_string(), 22));
        // Only password sign-in offered, then SOCKS 4, then a request to listen.
        assert_eq!(ask(&[5, 1, 2]).await.1, [5, 0xff]);
        assert!(ask(&[4, 1, 0, 80, 1, 2, 3, 4, 0]).await.0.is_err());
        assert_eq!(ask(&[5, 1, 0, 5, 2, 0, 1, 1, 2, 3, 4, 0, 80]).await.1[2..4], [5, 7]);
        assert!(ask(&[5, 1, 0, 5, 1, 0, 3, 3, b'a', b'\n', b'b', 0, 80]).await.0.is_err());
        assert!(ask(&[5]).await.0.is_err());
    }
}
