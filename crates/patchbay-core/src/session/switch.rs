//! Files as another user of the server, such as root. The server's own SFTP program is started with
//! `su` or `sudo`, and their question for a password is answered like a person would answer it. The
//! password is only ever the answer to that question: it is not part of a command, where other
//! users of the server could see it.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use russh::client::Msg;
use russh::{Channel, ChannelMsg, Pty};
use russh_sftp::client::SftpSession;

use super::connect::Connection;
use super::files::start_sftp;
use super::shell::sh_quote;
use crate::error::{AppError, Code, Result};
use crate::model::{Via, new_id};
use crate::secrets::Secret;
use crate::validate::printable;

/// How long the server may think. Refusing a password can take it a few seconds.
const PATIENCE: Duration = Duration::from_secs(25);

const PROGRAMS: &str = "/usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/lib/ssh/sftp-server \
                        /usr/libexec/sftp-server /usr/lib/sftp-server /usr/local/libexec/sftp-server";

enum Outcome {
    Open(SftpSession, String),
    /// The password was wrong, or it was not asked for and the door stayed shut.
    Refused(String),
    /// It will only talk to a terminal.
    NeedsTerminal,
}

/// Does the asking. `None` the first time, and after that what went wrong.
pub trait Passwords: Send {
    fn next(&mut self, trouble: Option<String>) -> impl Future<Output = Result<Secret>> + Send;
}

/// Opens the files of `user`, and says where that user's home is.
pub async fn open(conn: &Arc<Connection>, via: Via, user: &str, passwords: &mut impl Passwords) -> Result<(SftpSession, String)> {
    let (mut trouble, mut terminal) = (None, false);
    loop {
        match attempt(conn, via, user, terminal, &mut trouble, passwords).await? {
            Outcome::Open(s, home) => return Ok((s, home)),
            Outcome::NeedsTerminal if !terminal => terminal = true,
            Outcome::NeedsTerminal => return Err(refused(via, user, "it only works in a terminal")),
            Outcome::Refused(why) => match trouble_with(&why) {
                Some(t) => trouble = Some(t),
                None => return Err(refused(via, user, &why)),
            },
        }
    }
}

fn refused(via: Via, user: &str, why: &str) -> AppError {
    let program = if via == Via::Su { "su" } else { "sudo" };
    let why = printable(why, 200);
    let e = AppError::new(Code::NotAllowed, format!("{program} did not open the files of {user}: {}.", why.trim().trim_end_matches('.')));
    match via {
        Via::Sudo => e.hint("If you know that user\u{2019}s own password, use su instead."),
        Via::Su => e.hint("If your account may use sudo, try that instead."),
    }
}

/// Whether another password could help, and what to say about the last one.
fn trouble_with(said: &str) -> Option<String> {
    let s = said.to_lowercase();
    let wrong = ["authentication failure", "incorrect password", "sorry, try again", "permission denied", "sorry", "authentication token", "incorrect"];
    let never = ["not in the sudoers", "not allowed", "may not run", "not available", "does not exist", "unknown user", "no such", "expired", "tty"];
    (!never.iter().any(|n| s.contains(n)) && wrong.iter().any(|w| s.contains(w))).then(|| "That password was not accepted.".into())
}

/// Text that waits for an answer: a last line that ends in a colon.
fn asks(text: &str, prompt: &str) -> bool {
    let last = text.rsplit('\n').next().unwrap_or_default().trim_end();
    text.contains(prompt) || last.ends_with([':', '\u{ff1a}'])
}

fn command(via: Via, user: &str, prompt: &str, mark: &str) -> String {
    let start = format!("stty raw -echo 2>/dev/null; cd; for s in {PROGRAMS}; do if [ -x $s ]; then echo {mark}+; exec $s; fi; done; echo {mark}-");
    match via {
        // The other user may have an unusual shell, so that only starts a plain `sh`.
        Via::Su => format!("LC_ALL=C su {} -c {}", sh_quote(user), sh_quote(&format!("exec sh -c {}", sh_quote(&start)))),
        Via::Sudo => format!("LC_ALL=C sudo -S -H -p {} -u {} sh -c {}", sh_quote(prompt), sh_quote(user), sh_quote(&start)),
    }
}

async fn attempt(conn: &Arc<Connection>, via: Via, user: &str, terminal: bool, trouble: &mut Option<String>, passwords: &mut impl Passwords) -> Result<Outcome> {
    let lost = || AppError::new(Code::ConnectionLost, conn.end_reason().unwrap_or_else(|| "The connection was lost.".into()));
    let mut ch: Channel<Msg> = conn.target().channel_open_session().await.map_err(|_| {
        if conn.is_dead() { lost() } else { AppError::new(Code::ChannelRefused, "The server refused to open another session.") }
    })?;
    if terminal {
        // Every byte has to pass through untouched.
        let raw = [Pty::ECHO, Pty::ICANON, Pty::ISIG, Pty::IEXTEN, Pty::ICRNL, Pty::INLCR, Pty::IGNCR, Pty::IXON, Pty::IXOFF, Pty::ISTRIP, Pty::OPOST, Pty::ONLCR].map(|m| (m, 0));
        ch.request_pty(false, "dumb", 200, 24, 0, 0, &raw).await.map_err(|_| lost())?;
    }
    let id = new_id();
    let (prompt, mark) = (format!("[patchbay {}]", &id[..8]), format!("PATCHBAY-{}", &id[..18]));
    ch.exec(true, format!("sh -c {}", sh_quote(&command(via, user, &prompt, &mark)))).await.map_err(|_| lost())?;
    // What was said since the last answer, and whether there has been one.
    let (mut heard, mut answered, mut status) = (String::new(), false, None);
    loop {
        let m = tokio::time::timeout(PATIENCE, ch.wait()).await.map_err(|_| AppError::new(Code::Timeout, format!("The server took too long to let {user} in.")))?;
        match m {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => heard.push_str(&String::from_utf8_lossy(&data)),
            Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
            Some(ChannelMsg::Failure) => return Err(AppError::new(Code::ChannelRefused, "The server does not allow commands for this account.")),
            Some(ChannelMsg::Close) | None => {
                let s = heard.to_lowercase();
                if !terminal && !answered && (s.contains("tty") || s.contains("terminal")) {
                    return Ok(Outcome::NeedsTerminal);
                }
                let why = heard.lines().map(str::trim).rfind(|l| !l.is_empty() && !l.contains(&prompt) && !l.eq_ignore_ascii_case("password:"));
                let why = why.map(|l| l.trim_start_matches("Password: ").trim_start_matches("su: ").trim_start_matches("sudo: ").to_string());
                return Ok(Outcome::Refused(match why {
                    Some(w) => w,
                    None if answered => "incorrect password".into(),
                    None => format!("it ended with status {}", status.unwrap_or(1)),
                }));
            }
            Some(_) => {}
        }
        if heard.len() > 64 * 1024 {
            return Err(AppError::new(Code::Internal, "The server sent far more than expected."));
        }
        if heard.contains(&format!("{mark}-")) {
            return Err(AppError::new(Code::NotAllowed, format!("{user} was let in, but this server has no sftp-server program, which is needed to show files as another user.")));
        }
        if heard.contains(&format!("{mark}+")) {
            let (s, home) = start_sftp(ch).await.ok_or_else(|| AppError::new(Code::Internal, format!("The files of {user} could not be opened.")))?;
            return Ok(Outcome::Open(s, home));
        }
        if asks(&heard, &prompt) {
            if answered {
                // sudo asks again by itself. Starting over keeps both programs the same.
                let _ = ch.close().await;
                return Ok(Outcome::Refused("incorrect password".into()));
            }
            let password = passwords.next(trouble.take()).await?;
            let line = [password.as_bytes(), b"\n"].concat();
            ch.data_bytes(Bytes::from(line)).await.map_err(|_| lost())?;
            (heard, answered) = (String::new(), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_prompt_looks_like() {
        assert!(asks("Password: ", "[p]") && asks("Welcome\nPasswort: ", "[p]") && asks("\u{5bc6}\u{7801}\u{ff1a}", "[p]") && asks("[p]", "[p]"));
        assert!(!asks("Password: \n", "[p]") && !asks("su: Authentication failure\n", "[p]") && !asks("", "[p]"));
    }

    #[test]
    fn which_refusals_deserve_another_try() {
        for s in ["Authentication failure", "Sorry, try again.", "incorrect password", "Sorry"] {
            assert!(trouble_with(s).is_some(), "{s}");
        }
        for s in ["tester is not in the sudoers file.", "user bob does not exist", "This account is currently not available.", "sorry, you must have a tty to run sudo", "it ended with status 1"] {
            assert!(trouble_with(s).is_none(), "{s}");
        }
    }

    #[test]
    fn a_name_cannot_become_a_command() {
        let c = command(Via::Su, "x'; id #", "[p]", "M");
        assert!(c.starts_with("LC_ALL=C su 'x'\\''; id #' -c '"));
    }
}
