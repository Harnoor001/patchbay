//! Databases on a server, through the client programs that are installed there.
//!
//! The client runs on the server, in a terminal, as if the user had signed in and typed its name.
//! When it asks for the password, Patchbay answers. The password is never part of a command.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::{Notify, mpsc};

use crate::error::{AppError, Code, Result};
use crate::model::{DbKind, DbSignIn, SavedDatabase};
use crate::secrets::Secret;
use crate::session::scp::command;
use crate::session::shell::Input;
use crate::session::{Event, Sink};
use crate::validate;

const NO_CLIENT: u32 = 97;
const NO_DOCKER: u32 = 98;
const SUDO_ASKS: &str = "Password for sudo: ";

/// `$1` names of the client, `$2` the system user to run it as, `$3` the container it is in.
const RUN: &str = r#"
export PATH="$PATH:/usr/local/bin:/opt/homebrew/bin:/usr/local/mysql/bin:/usr/local/pgsql/bin:/snap/bin:$HOME/.local/bin:$HOME/bin" LC_MESSAGES=C
[ -z "$LC_ALL" ] || { LANG=$LC_ALL; export LANG; unset LC_ALL; }
names=$1 who=$2 box=$3 asks=$4; shift 4
if [ -n "$box" ]; then
  c=$(command -v docker || command -v podman) || exit 98
  exec "$c" exec -it -e TERM -e LC_MESSAGES=C ${who:+-u "$who"} "$box" sh -c 'for n in $0; do command -v "$n" >/dev/null 2>&1 && exec "$n" "$@"; done; exit 97' "$names" "$@"
fi
for n in $names; do
  c=$(command -v "$n") || continue
  [ -n "$who" ] || exec "$c" "$@"
  cd /
  exec sudo -H -p "$asks" -u "$who" -- "$c" "$@"
done
exit 97"#;

impl DbKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Postgres => "PostgreSQL",
            Self::Mongodb => "MongoDB",
            Self::Cassandra => "Cassandra",
            Self::Redis => "Redis",
        }
    }

    pub fn port(self) -> u16 {
        match self {
            Self::Mysql => 3306,
            Self::Postgres => 5432,
            Self::Mongodb => 27017,
            Self::Cassandra => 9042,
            Self::Redis => 6379,
        }
    }

    /// The programs that can talk to it, best first.
    fn clients(self) -> &'static str {
        match self {
            Self::Mysql => "mysql mariadb",
            Self::Postgres => "psql",
            Self::Mongodb => "mongosh mongo",
            Self::Cassandra => "cqlsh",
            Self::Redis => "redis-cli valkey-cli",
        }
    }

    /// Whether a line is this client asking for the password.
    fn asks(self, line: &str) -> bool {
        let line = line.trim().to_lowercase();
        match self {
            Self::Postgres => line.ends_with(':') && line.starts_with("password") && line.len() < 200,
            Self::Redis => line == "please input password:",
            Self::Cassandra => line == "password:",
            Self::Mysql | Self::Mongodb => line == "enter password:",
        }
    }
}

/// What clients say when they are turned away.
fn refusal(text: &str) -> bool {
    let t = text.to_lowercase();
    // MySQL also says "Access denied for user … to database …", and then the password was right.
    (t.contains("access denied") && !t.contains("to database"))
        || ["authentication failed", "authentication failed", "auth failed", "bad credentials", "wrongpass", "are incorrect"].iter().any(|w| t.contains(w))
}

pub fn check(d: &mut SavedDatabase) -> Result<()> {
    let odd = |s: &str| s.chars().count() > 128 || s.chars().any(char::is_control) || s.starts_with('-');
    if d.name.trim().is_empty() {
        d.name = if d.database.trim().is_empty() { d.kind.name().into() } else { d.database.trim().into() };
    }
    d.name = validate::label(&d.name, "database", 80)?;
    d.host = validate::hostname(if d.host.trim().is_empty() { "localhost" } else { &d.host })?;
    if d.port == 0 {
        d.port = d.kind.port();
    }
    for (s, what) in [(&mut d.username, "username"), (&mut d.database, "database name"), (&mut d.auth_database, "database name")] {
        *s = s.trim().into();
        if odd(s) {
            return Err(AppError::invalid(format!("That {what} is too long, or begins with a dash.")));
        }
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    d.run_as = d.run_as.trim().into();
    let known = !d.run_as.is_empty() && d.run_as.len() <= 64 && !d.run_as.starts_with('-') && d.run_as.chars().all(|c| plain(c) || "@\\".contains(c));
    if d.sign_in == DbSignIn::System && !known {
        return Err(AppError::invalid("Enter the user of the server that may open this database, such as root or postgres."));
    }
    // Some clients take a whole address here, and people paste those with the password in them.
    if d.database.contains("://") || (d.kind == DbKind::Postgres && d.database.contains('=')) || (d.kind == DbKind::Mongodb && d.database.contains(['/', ':'])) {
        return Err(AppError::invalid("Enter only the name of the database.").hint(format!("The address, username and password have their own fields. The password is kept in {}.", if cfg!(windows) { "Windows Credential Manager" } else { "the Keychain" })));
    }
    // Only MongoDB, Redis and PostgreSQL manage without a name.
    if d.sign_in == DbSignIn::Password && d.username.is_empty() && matches!(d.kind, DbKind::Mysql | DbKind::Cassandra | DbKind::Mongodb) {
        return Err(AppError::invalid("Enter the username of the database."));
    }
    d.container = d.container.trim().into();
    if !d.container.is_empty() && !(d.container.len() <= 128 && d.container.chars().all(plain) && d.container.starts_with(|c: char| c.is_ascii_alphanumeric())) {
        return Err(AppError::invalid("That is not the name of a container."));
    }
    Ok(())
}

/// The command line that opens the database. It holds no secret.
pub fn open(d: &SavedDatabase) -> String {
    let password = d.sign_in == DbSignIn::Password;
    // A client that finds its server without help is left to do so: that also works over a socket.
    let usual = d.host == "localhost" && d.port == d.kind.port();
    let host = if d.host == "localhost" { "127.0.0.1" } else { &d.host };
    let mut args: Vec<String> = vec![];
    let mut flag = |name: &str, value: &str| {
        if !value.is_empty() {
            args.push(format!("{name}{value}"));
        }
    };
    match d.kind {
        DbKind::Mysql => {
            if !usual {
                flag("--host=", host);
                flag("--port=", &d.port.to_string());
            }
            flag("--user=", &d.username);
            flag("--database=", &d.database);
            flag("--password", if password { " " } else { "" });
        }
        DbKind::Postgres => {
            // Over a socket PostgreSQL goes by the user of the server and never asks.
            if password || !usual {
                flag("--host=", host);
                flag("--port=", &d.port.to_string());
            }
            flag("--username=", &d.username);
            flag("--dbname=", if d.database.is_empty() { "postgres" } else { &d.database });
        }
        DbKind::Mongodb => {
            flag("", &d.database);
            if !usual {
                flag("--host=", host);
                flag("--port=", &d.port.to_string());
            }
            if d.tls {
                flag("--tls", " ");
            }
            if password {
                flag("--username=", &d.username);
                flag("--authenticationDatabase=", if d.auth_database.is_empty() { "admin" } else { &d.auth_database });
                flag("--password", " ");
            }
        }
        DbKind::Cassandra => {
            if password {
                flag("--username=", &d.username);
            }
            flag("--keyspace=", &d.database);
            if d.tls {
                flag("--ssl", " ");
            }
            if !usual {
                flag("", host);
                flag("", &d.port.to_string());
            }
        }
        DbKind::Redis => {
            if !usual {
                args.extend(["-h".into(), host.into(), "-p".into(), d.port.to_string()]);
            }
            if !d.database.is_empty() {
                args.extend(["-n".into(), d.database.clone()]);
            }
            if d.tls {
                args.push("--tls".into());
            }
            if password {
                if !d.username.is_empty() {
                    args.extend(["--user".into(), d.username.clone()]);
                }
                args.push("--askpass".into());
            }
        }
    }
    let args: Vec<&str> = args.iter().map(|a| a.trim_end()).collect();
    let who = if d.sign_in == DbSignIn::System { d.run_as.as_str() } else { "" };
    command(RUN, &[&[d.kind.clients(), who, &d.container, SUDO_ASKS][..], &args].concat())
}

/// Why a client did not start, from its exit status.
pub fn missing(d: &SavedDatabase, server: &str, status: Option<u32>) -> Option<AppError> {
    let client = d.kind.clients().split(' ').next().unwrap_or_default();
    match status? {
        NO_CLIENT if d.container.is_empty() => Some(
            AppError::new(Code::NotFound, format!("{client} is not installed on {server}."))
                .hint("Install it there, give the name of the container the database runs in, or open its port on this computer."),
        ),
        NO_CLIENT => Some(AppError::new(Code::NotFound, format!("There is no {client} in the container \u{201c}{}\u{201d}.", d.container))),
        NO_DOCKER => Some(AppError::new(Code::NotFound, format!("Neither Docker nor Podman was found on {server}."))),
        _ => None,
    }
}

/// How much a client may say before it asks. What comes later is the user's own business.
const ASKS_WITHIN: usize = 16 * 1024;
const ANSWERS_WITHIN: usize = 8 * 1024;
const PAUSE: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Heard {
    line: Vec<u8>,
    before: usize,
    after: Vec<u8>,
    sudo: Option<Secret>,
    password: Option<Secret>,
    given: bool,
    done: bool,
}

/// Stands between a client and the screen, and answers the two questions it knows. Each password
/// is sent once at most, so whatever a server prints later, it does not get another.
pub struct Answering {
    to: Arc<dyn Sink>,
    keys: mpsc::Sender<Input>,
    kind: DbKind,
    heard: Mutex<Heard>,
    pub given: Notify,
}

impl Answering {
    pub fn new(to: Arc<dyn Sink>, keys: mpsc::Sender<Input>, kind: DbKind, sudo: Option<Secret>, password: Option<Secret>) -> Arc<Self> {
        Arc::new(Self { to, keys, kind, heard: Mutex::new(Heard { sudo, password, ..Default::default() }), given: Notify::new() })
    }

    /// Whether the password was sent, and turned down.
    pub fn refused(&self) -> bool {
        let h = self.heard.lock().unwrap();
        h.given && !h.done && refusal(&String::from_utf8_lossy(&h.after))
    }

    /// Whether the client shows its own prompt after the password, as in `mysql> ` or `shop=# `.
    pub fn is_ready(&self) -> bool {
        let h = self.heard.lock().unwrap();
        let last = h.after.rsplit(|b| matches!(b, b'\n' | b'\r')).find(|l| !plain(l).trim().is_empty());
        h.given && last.is_some_and(|l| plain(l).trim_end().ends_with(['>', '#']))
    }

    pub fn was_given(&self) -> bool {
        self.heard.lock().unwrap().given
    }

    /// The password turned out to be right. From here on nothing is listened to.
    pub fn settled(&self) {
        let mut h = self.heard.lock().unwrap();
        (h.done, h.sudo, h.password) = (true, None, None);
    }

    fn listen(&self, bytes: &[u8]) {
        let mut h = self.heard.lock().unwrap();
        if h.done {
            return;
        }
        if h.given {
            let room = ANSWERS_WITHIN.saturating_sub(h.after.len());
            h.after.extend(&bytes[..bytes.len().min(room)]);
            return;
        }
        h.before += bytes.len();
        if h.before > ASKS_WITHIN {
            (h.done, h.sudo, h.password) = (true, None, None);
            return;
        }
        for b in bytes {
            if matches!(b, b'\n' | b'\r') { h.line.clear() } else { h.line.push(*b) }
        }
        let line = plain(&h.line);
        let answer = if line.trim() == SUDO_ASKS.trim() {
            h.sudo.take()
        } else if self.kind.asks(&line) {
            let p = h.password.take();
            h.given = p.is_some();
            p
        } else {
            None
        };
        if let Some(p) = answer {
            h.line.clear();
            let (keys, line) = (self.keys.clone(), Input::Secret([p.as_bytes(), b"\r"].concat().into()));
            // Programs ask first and stop showing what is typed right after. An answer that is too
            // quick would be on the screen, or lost.
            tokio::spawn(async move {
                tokio::time::sleep(PAUSE).await;
                let _ = keys.send(line).await;
            });
            if h.given {
                self.given.notify_one();
            }
        }
    }
}

impl Sink for Answering {
    fn event(&self, event: Event) {
        self.to.event(event);
    }
    fn data(&self, bytes: Bytes) {
        self.listen(&bytes);
        self.to.data(bytes);
    }
}

/// Text without the codes that colour it, move the cursor or name the window.
fn plain(bytes: &[u8]) -> String {
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
        } else if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b']') {
            while i < bytes.len() && bytes[i] != 0x07 && !(bytes[i] == b'\\' && bytes[i - 1] == 0x1b) {
                i += 1;
            }
        } else if bytes[i] >= b' ' {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Screen(Mutex<Vec<u8>>);
    impl Sink for Screen {
        fn event(&self, _: Event) {}
        fn data(&self, b: Bytes) {
            self.0.lock().unwrap().extend(b);
        }
    }

    fn db(kind: DbKind) -> SavedDatabase {
        SavedDatabase { kind, username: "app".into(), ..Default::default() }
    }

    async fn asked(kind: DbKind, chunks: &[&str]) -> (Vec<String>, bool) {
        let screen = Arc::new(Screen(Mutex::default()));
        let (tx, mut rx) = mpsc::channel(8);
        let secret = |s: &str| Some(crate::core::secret(s.to_string()));
        let a = Answering::new(screen, tx, kind, secret("mine"), secret("its"));
        for c in chunks {
            a.data(Bytes::copy_from_slice(c.as_bytes()));
        }
        let refused = a.refused();
        drop(a);
        let mut sent = vec![];
        while let Some(Input::Secret(b)) = rx.recv().await {
            sent.push(String::from_utf8(b.to_vec()).unwrap());
        }
        (sent, refused)
    }

    #[tokio::test]
    async fn answers_once_and_only_the_question_itself() {
        assert_eq!(asked(DbKind::Mysql, &["Enter pass", "word: "]).await.0, ["its\r"]);
        assert_eq!(asked(DbKind::Mongodb, &["\x1b[1GEnter password: "]).await.0, ["its\r"]);
        assert_eq!(asked(DbKind::Mongodb, &["\x1b]0;mongosh mongodb://<credentials>@db/x\x07Enter pass", "word: "]).await.0, ["its\r"]);
        assert_eq!(asked(DbKind::Mongodb, &["\x1b]0;a title\x1b\\Enter password: "]).await.0, ["its\r"]);
        assert_eq!(asked(DbKind::Postgres, &["Password for user app: "]).await.0, ["its\r"]);
        assert_eq!(asked(DbKind::Mysql, &[SUDO_ASKS, "\r\n", "Enter password: "]).await.0, ["mine\r", "its\r"]);
        // A second time, somebody else is asking.
        assert_eq!(asked(DbKind::Mysql, &["Enter password: ", "\r\nmysql> ", "\r\nEnter password: "]).await.0, ["its\r"]);
        assert!(asked(DbKind::Mysql, &["please type: Enter password: "]).await.0.is_empty());
        assert!(asked(DbKind::Cassandra, &["Enter password: "]).await.0.is_empty());
        assert!(asked(DbKind::Mysql, &[&"x".repeat(ASKS_WITHIN + 1), "\nEnter password: "]).await.0.is_empty());
    }

    #[tokio::test]
    async fn knows_when_the_client_is_ready() {
        let (tx, _rx) = mpsc::channel(8);
        let a = Answering::new(Arc::new(Screen(Mutex::default())), tx, DbKind::Mongodb, None, Some(crate::core::secret("x".into())));
        let say = |s: &str| a.data(Bytes::copy_from_slice(s.as_bytes()));
        say("shop> \r\nEnter password: ");
        assert!(!a.is_ready(), "that was before the password");
        say("\r\nConnecting to: <address>\r\nPlease wait");
        assert!(!a.is_ready());
        say("\r\n\x1b[1G\x1b[0J\x1b[33mshop\x1b[39m> \x1b[7G");
        assert!(a.is_ready() && !a.refused());
    }

    #[tokio::test]
    async fn notices_a_refusal_only_after_the_answer() {
        assert!(asked(DbKind::Mysql, &["Enter password: ", "\r\nERROR 1045 (28000): Access denied for user"]).await.1);
        assert!(!asked(DbKind::Mysql, &["Access denied\r\n", "Enter password: ", "\r\nWelcome"]).await.1);
        assert!(!asked(DbKind::Mysql, &["Enter password: ", "\r\nERROR 1044 (42000): Access denied for user 'app'@'%' to database 'x'"]).await.1);
        let far = format!("Welcome{}access denied", " ".repeat(ANSWERS_WITHIN));
        assert!(!asked(DbKind::Mysql, &["Enter password: ", &far]).await.1);
    }

    #[test]
    fn commands_are_quoted_and_hold_no_surprises() {
        let mut d = SavedDatabase { database: "it's; $(id)".into(), host: "db.example.com".into(), port: 3307, ..db(DbKind::Mysql) };
        check(&mut d).unwrap();
        let c = open(&d);
        assert!(c.contains(r"'--database=it'\''s; $(id)'") && c.contains("'--host=db.example.com' '--port=3307'"), "{c}");
        assert!(c.ends_with("'--password'"), "{c}");
        for bad in ["-x", "a\nb"] {
            assert!(check(&mut SavedDatabase { database: bad.into(), ..db(DbKind::Mysql) }).is_err());
            assert!(check(&mut SavedDatabase { username: bad.into(), ..db(DbKind::Mysql) }).is_err());
        }
        for (kind, bad) in [(DbKind::Postgres, "postgres://app:pw@db/x"), (DbKind::Postgres, "host=db password=x"), (DbKind::Mongodb, "db:27017/x")] {
            assert!(check(&mut SavedDatabase { database: bad.into(), ..db(kind) }).is_err());
        }
        for bad in ["-x", "a b", "a;b", "$(id)"] {
            assert!(check(&mut SavedDatabase { container: bad.into(), ..db(DbKind::Mysql) }).is_err());
            assert!(check(&mut SavedDatabase { run_as: bad.into(), sign_in: DbSignIn::System, ..db(DbKind::Postgres) }).is_err());
        }
        let mut d = db(DbKind::Postgres);
        check(&mut d).unwrap();
        assert_eq!((d.name.as_str(), d.host.as_str(), d.port), ("PostgreSQL", "localhost", 5432));
    }
}
