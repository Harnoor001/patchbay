//! Everything that is saved to disk. No secret ever appears in these types: saved passwords
//! and passphrases live in the OS keychain, and only a "there is one" flag lives here.

use crate::session::access::Access;
use serde::{Deserialize, Serialize};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AuthMethod {
    #[default]
    Key,
    Agent,
    Password,
}

/// A machine to pass through on the way to the target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Jump {
    /// Another saved host, with its own profile, key and known_hosts entry.
    Host { host_id: String, profile_id: Option<String> },
    /// A bare address. Uses the agent, then the same key as the target.
    Address { hostname: String, port: u16, username: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Advanced {
    pub connect_timeout_secs: u32,
    /// 0 turns keepalives off.
    pub keepalive_secs: u32,
    pub term: String,
    /// Typed into the shell once it is open.
    pub startup_command: String,
    pub env: Vec<EnvVar>,
    /// Run the shell inside tmux on the server, so it survives a lost connection.
    pub tmux: bool,
    /// Let the server ask this computer's agent to sign.
    pub forward_agent: bool,
    /// Show windows of programs that run on the server.
    pub forward_x11: bool,
}

impl Default for Advanced {
    fn default() -> Self {
        Self {
            connect_timeout_secs: 15,
            keepalive_secs: 30,
            term: "xterm-256color".into(),
            startup_command: String::new(),
            env: Vec::new(),
            tmux: false,
            forward_agent: false,
            forward_x11: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

/// What the other side speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    #[default]
    Ssh,
    Telnet,
    Serial,
    /// Only files, no terminal.
    Ftp,
}

/// How FTP is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Encryption {
    /// Begins right after connecting, before anything is said. If the server cannot, that is the end.
    #[default]
    Tls,
    /// The older way, on a port of its own.
    FromTheStart,
    /// Anyone on the network can read everything.
    Off,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Telnet => "Telnet",
            Self::Serial => "a serial port",
            Self::Ftp => "FTP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Flow {
    #[default]
    None,
    Software,
    Hardware,
}

/// How a serial port is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Line {
    pub speed: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
}

impl Default for Line {
    fn default() -> Self {
        Self { speed: 115_200, data_bits: 8, parity: Parity::None, stop_bits: 1, flow: Flow::None }
    }
}

/// How one user of a server becomes another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Via {
    /// With the other user’s password.
    #[default]
    Su,
    /// With one’s own.
    Sudo,
}

/// Another user of the server, whose files have been opened from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtherUser {
    pub name: String,
    pub via: Via,
    #[serde(default)]
    pub has_saved_password: bool,
}

/// One way of reaching a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub protocol: Protocol,
    /// For a serial port, its path.
    pub hostname: String,
    pub port: u16,
    /// May be empty where nobody asks for one.
    pub username: String,
    #[serde(default)]
    pub auth: AuthMethod,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default)]
    pub jumps: Vec<Jump>,
    /// A program on this computer that carries the connection, as in `ProxyCommand`.
    #[serde(default)]
    pub proxy_command: String,
    #[serde(default)]
    pub advanced: Advanced,
    #[serde(default)]
    pub line: Line,
    #[serde(default)]
    pub encryption: Encryption,
    #[serde(default)]
    pub has_saved_password: bool,
    /// A password for sudo that is not the one for signing in.
    #[serde(default)]
    pub has_saved_sudo: bool,
    /// The IP address its name led to the last time.
    #[serde(default)]
    pub last_address: Option<String>,
    #[serde(default)]
    pub users: Vec<OtherUser>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastResult {
    pub ok: bool,
    pub at: i64,
    #[serde(default)]
    pub message: Option<String>,
}

/// Where a host came from, so a later change to `~/.ssh/config` can be offered as an update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOrigin {
    pub alias: String,
    pub signature: String,
    /// The profile the config entry was read into.
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub default_profile_id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub last_connected_at: Option<i64>,
    #[serde(default)]
    pub last_result: Option<LastResult>,
    #[serde(default)]
    pub config_origin: Option<ConfigOrigin>,
}

impl Host {
    pub fn profile(&self, id: Option<&str>) -> Option<&Profile> {
        let wanted = id.unwrap_or(&self.default_profile_id);
        self.profiles
            .iter()
            .find(|p| p.id == wanted)
            .or_else(|| if id.is_none() { self.profiles.first() } else { None })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    #[serde(default)]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ForwardKind {
    /// A port on this computer that leads to a place the server can reach.
    #[default]
    Local,
    /// A port on the server that leads to a place this computer can reach.
    Remote,
    /// A SOCKS proxy on this computer that goes out from the server.
    Dynamic,
}

/// A saved port forward. The listening end is always on the loopback address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    #[serde(default)]
    pub id: String,
    pub host_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: ForwardKind,
    pub listen_port: u16,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
    /// Read from ~/.ssh/config, so a later import may replace it.
    #[serde(default)]
    pub from_config: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DbKind {
    /// MariaDB too.
    #[default]
    Mysql,
    Postgres,
    Mongodb,
    Cassandra,
    Redis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DbSignIn {
    #[default]
    Password,
    /// As a user of the server, such as root or postgres, through sudo.
    System,
    None,
}

/// A database that a server can open.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedDatabase {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub kind: DbKind,
    /// As seen from the server, so usually localhost.
    pub host: String,
    /// 0 stands for the usual one.
    pub port: u16,
    pub username: String,
    pub database: String,
    /// MongoDB: where the user was made.
    pub auth_database: String,
    pub tls: bool,
    pub sign_in: DbSignIn,
    /// The user of the server for `DbSignIn::System`.
    pub run_as: String,
    /// The Docker or Podman container it runs in, if it does.
    pub container: String,
    pub has_saved_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedCommand {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub command: String,
}

/// A session to open again the next time the app starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTab {
    pub host_id: String,
    pub profile_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum KeyOrigin {
    #[default]
    Discovered,
    Imported,
    Generated,
}

/// What the user has said about a key. The key itself stays in its file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct KeyRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Index into the cord palette.
    pub cord: u8,
    pub private_path: Option<String>,
    pub public_path: Option<String>,
    pub fingerprint: Option<String>,
    pub hidden: bool,
    pub origin: KeyOrigin,
    pub added_at: i64,
    pub has_saved_passphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub host_id: String,
    pub profile_id: String,
    pub key_id: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub ok: bool,
    pub message: Option<String>,
    /// The other terminal app it was opened in. How it went there is not known.
    #[serde(default)]
    pub opened_in: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TerminalSettings {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_style: String,
    pub cursor_blink: bool,
    pub scrollback: u32,
    /// "app" follows the app theme, otherwise "dark" or "light".
    pub theme: String,
    /// Which set of colours: the app's own, or a well-known scheme.
    pub palette: String,
    pub copy_on_select: bool,
    pub option_as_meta: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 13.0,
            line_height: 1.25,
            cursor_style: "block".into(),
            cursor_blink: true,
            scrollback: 10_000,
            theme: "app".into(),
            palette: "patchbay".into(),
            copy_on_select: false,
            option_as_meta: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme: String,
    /// The size of the interface in percent. The terminal has its own.
    pub interface_size: u16,
    pub terminal: TerminalSettings,
    pub confirm_close: bool,
    /// "builtin", or the id of another terminal app to open connections in.
    pub open_in: String,
    pub watch_ssh_config: bool,
    /// Connect again by itself after the network drops.
    pub auto_reconnect: bool,
    pub restore_tabs: bool,
    /// Ask for Touch ID or the login password before a saved secret is used.
    pub touch_id: bool,
    /// Show a button that enters the saved password where sudo asks for it.
    pub offer_passwords: bool,
    /// Terminals on this computer. Off until agreed to in a system dialog.
    pub local_terminal: bool,
    /// "ask", "on" or "off": whether to look for a new version once a day.
    pub updates: String,
    /// Tell when a command ends that ran for this many seconds. Zero is never.
    pub tell_after: u32,
    /// The user has been offered notifications, so it does not come up again.
    pub tell_offered: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            interface_size: 100,
            terminal: TerminalSettings::default(),
            confirm_close: true,
            open_in: "builtin".into(),
            watch_ssh_config: true,
            auto_reconnect: true,
            restore_tabs: false,
            touch_id: false,
            offer_passwords: true,
            local_terminal: false,
            updates: "ask".into(),
            tell_after: 30,
            tell_offered: false,
        }
    }
}

pub const SCHEMA_VERSION: u32 = 2;

/// A server's certificate that nobody vouches for, but the user does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    pub hostname: String,
    pub port: u16,
    pub fingerprint: String,
}

impl Certificate {
    pub fn is_for(&self, host: &str, port: u16) -> bool {
        self.hostname.eq_ignore_ascii_case(host) && self.port == port
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Database {
    pub version: u32,
    pub hosts: Vec<Host>,
    pub keys: Vec<KeyRecord>,
    pub workspaces: Vec<Workspace>,
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    /// Aliases the user chose not to import.
    pub ignored_aliases: Vec<String>,
    pub first_import_done: bool,
    pub forwards: Vec<Forward>,
    pub commands: Vec<SavedCommand>,
    pub databases: Vec<SavedDatabase>,
    /// Which keys open which server, as last seen there.
    pub access: Vec<Access>,
    /// Certificates that the user has said yes to.
    pub certificates: Vec<Certificate>,
    /// `ProxyCommand` programs the user has agreed to run on this computer.
    pub approved_programs: Vec<String>,
    pub open_tabs: Vec<OpenTab>,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            hosts: vec![],
            keys: vec![],
            workspaces: vec![],
            settings: Settings::default(),
            history: vec![],
            ignored_aliases: vec![],
            first_import_done: false,
            forwards: vec![],
            commands: vec![],
            databases: vec![],
            access: vec![],
            certificates: vec![],
            approved_programs: vec![],
            open_tabs: vec![],
        }
    }
}
