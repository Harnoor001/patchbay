//! Docker and Podman containers on a server, through the server's own command line.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Code, Result};
use crate::session::connect::Connection;
use crate::validate::printable;

const PATH: &str = r#"PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"; c=$(command -v docker || command -v podman)"#;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub running: bool,
    /// For example "Up 3 days".
    pub status: String,
    pub ports: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Start,
    Stop,
    Restart,
}

/// Goes into a command line, so only what an id is made of is let through.
fn id(raw: &str) -> Result<&str> {
    if (12..=64).contains(&raw.len()) && raw.chars().all(|c| c.is_ascii_hexdigit()) { Ok(raw) } else { Err(AppError::invalid("That is not a container id.")) }
}

fn command(what: &str) -> String {
    format!("sh -c '{PATH}; [ -n \"$c\" ] || {{ echo @none; exit 0; }}; exec \"$c\" {what}'")
}

pub fn shell(container: &str) -> Result<String> {
    Ok(command(&format!("exec -it {} sh -c \"command -v bash >/dev/null 2>&1 && exec bash; exec sh\"", id(container)?)))
}

pub fn logs(container: &str) -> Result<String> {
    Ok(command(&format!("logs --tail 500 -f {}", id(container)?)))
}

fn complaint(said: String) -> AppError {
    let e = AppError::new(Code::Io, "The server would not answer about its containers.");
    match said {
        s if s.contains("permission denied") => e.hint("This account may not use Docker. An administrator can add it to the docker group."),
        s if s.contains("connect to the Docker daemon") => e.hint("Docker is installed there but not running."),
        s if !s.is_empty() => e.hint(format!("It said: {s}")),
        _ => e,
    }
}

pub async fn list(conn: &Connection) -> Result<Vec<Container>> {
    let format = r"{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}";
    let out = conn.exec(&command(&format!("ps -a --no-trunc --format \"{format}\"")), &[], Duration::from_secs(20)).await?;
    let text = out.text();
    if text.trim() == "@none" {
        return Err(AppError::new(Code::NotFound, "Neither Docker nor Podman was found on this server."));
    }
    if !out.ok() {
        return Err(complaint(out.complaint()));
    }
    Ok(parse(&text))
}

fn parse(text: &str) -> Vec<Container> {
    let mut all: Vec<Container> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [cid, name, image, state, status, ports] = f[..] else { return None };
            id(cid).ok()?;
            let show = |s: &str| printable(s, 200);
            Some(Container { id: cid.into(), name: show(name), image: show(image), running: state == "running", status: show(status), ports: show(ports) })
        })
        .collect();
    all.sort_by(|a, b| (!a.running, &a.name).cmp(&(!b.running, &b.name)));
    all
}

pub async fn act(conn: &Connection, container: &str, action: Action) -> Result<()> {
    let verb = match action {
        Action::Start => "start",
        Action::Stop => "stop",
        Action::Restart => "restart",
    };
    // Stopping waits up to ten seconds for the program inside before it is ended.
    let out = conn.exec(&command(&format!("{verb} {}", id(container)?)), &[], Duration::from_secs(60)).await?;
    if out.ok() { Ok(()) } else { Err(complaint(out.complaint())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_refuses() {
        let a = "0123456789ab";
        let text = format!("{a}\tweb\tnginx:1\texited\tExited (0) 2 days ago\t\n{a}cd\tdb\tpostgres\trunning\tUp 3 days\t0.0.0.0:5432->5432/tcp\nWARNING: odd\n$(id)\tx\ty\trunning\tz\t\n");
        let l = parse(&text);
        assert_eq!(l.iter().map(|c| (c.name.as_str(), c.running)).collect::<Vec<_>>(), [("db", true), ("web", false)]);
        for bad in ["", "abc", "$(id)aaaaaaaaaa", "0123456789ab; rm", "-0123456789ab"] {
            assert!(shell(bad).is_err() && logs(bad).is_err());
        }
        assert_eq!(shell(a).unwrap().matches('\'').count(), 2);
    }
}
