// Mirrors crates/patchbay-core/src/model.rs and the types around it.

export type AuthMethod = "key" | "agent" | "password";

/** What the other side speaks. SSH has everything, FTP has files, and the others have a terminal. */
export type Protocol = "ssh" | "ftp" | "telnet" | "serial";

/** How FTP is encrypted: when the server is asked to, from the first byte, or not at all. */
export type Encryption = "tls" | "fromTheStart" | "off";

/** How a serial port is set. */
export interface Line {
  speed: number;
  dataBits: number;
  parity: "none" | "odd" | "even";
  stopBits: number;
  flow: "none" | "software" | "hardware";
}

export interface SerialPort {
  path: string;
  /** What the adapter calls itself, if it is a USB one. */
  name: string | null;
}

export type Jump =
  | { kind: "host"; hostId: string; profileId: string | null }
  | { kind: "address"; hostname: string; port: number; username: string | null };

export interface Advanced {
  connectTimeoutSecs: number;
  keepaliveSecs: number;
  term: string;
  startupCommand: string;
  env: { name: string; value: string }[];
  /** Keep the shell alive on the server between connections. */
  tmux: boolean;
  forwardAgent: boolean;
  forwardX11: boolean;
}

/** How one user of a server becomes another: with that user's password, or with one's own. */
export type Via = "su" | "sudo";
export interface OtherUser {
  name: string;
  via: Via;
  hasSavedPassword: boolean;
}

export interface Profile {
  id: string;
  name: string;
  protocol: Protocol;
  /** For a serial port, its path. */
  hostname: string;
  port: number;
  username: string;
  auth: AuthMethod;
  keyId: string | null;
  jumps: Jump[];
  proxyCommand: string;
  advanced: Advanced;
  line: Line;
  encryption: Encryption;
  hasSavedPassword: boolean;
  /** A password for sudo that is not the one above. */
  hasSavedSudo: boolean;
  /** The IP address its name led to the last time. */
  lastAddress: string | null;
  /** Users whose files have been opened from here. */
  users: OtherUser[];
}

export interface Host {
  id: string;
  name: string;
  description: string;
  notes: string;
  tags: string[];
  workspaceId: string | null;
  pinned: boolean;
  profiles: Profile[];
  defaultProfileId: string;
  createdAt: number;
  updatedAt: number;
  lastConnectedAt: number | null;
  lastResult: { ok: boolean; at: number; message: string | null } | null;
  configOrigin: { alias: string; signature: string; profileId: string } | null;
}

export interface Key {
  id: string;
  name: string;
  description: string;
  cord: number;
  hidden: boolean;
  origin: "discovered" | "imported" | "generated";
  addedAt: number;
  hasSavedPassphrase: boolean;
  fileName: string;
  privatePath: string | null;
  publicPath: string | null;
  hasPrivate: boolean;
  hasPublic: boolean;
  algorithm: string | null;
  bits: number | null;
  fingerprint: string | null;
  comment: string;
  encrypted: boolean;
  format: string | null;
  hardware: boolean;
  createdAt: number | null;
  tooOpen: boolean;
  mismatched: boolean;
  inAgent: boolean;
  certificate: { name: string; users: string[]; until: number | null; expired: boolean; authority: string } | null;
}

export interface Workspace {
  id: string;
  name: string;
}

export interface TerminalSettings {
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  cursorStyle: "block" | "bar" | "underline";
  cursorBlink: boolean;
  scrollback: number;
  theme: "app" | "dark" | "light";
  palette: string;
  copyOnSelect: boolean;
  optionAsMeta: boolean;
}

export interface Settings {
  theme: "system" | "light" | "dark";
  interfaceSize: number;
  terminal: TerminalSettings;
  confirmClose: boolean;
  openIn: string;
  watchSshConfig: boolean;
  autoReconnect: boolean;
  restoreTabs: boolean;
  touchId: boolean;
  offerPasswords: boolean;
  localTerminal: boolean;
  updates: "ask" | "on" | "off";
  /** Tell when a command ends that ran for this many seconds. Zero is never. */
  tellAfter: number;
  tellOffered: boolean;
}

export type ForwardKind = "local" | "remote" | "dynamic";

export interface Forward {
  id: string;
  hostId: string;
  name: string;
  kind: ForwardKind;
  listenPort: number;
  targetHost: string;
  targetPort: number;
  fromConfig: boolean;
}

export type DbKind = "mysql" | "postgres" | "mongodb" | "cassandra" | "redis";
/** With a password of its own, as a user of the server through sudo, or with nothing. */
export type DbSignIn = "password" | "system" | "none";

/** A database that a server can open with the client installed there. */
export interface SavedDatabase {
  id: string;
  hostId: string;
  name: string;
  kind: DbKind;
  /** As seen from the server. */
  host: string;
  port: number;
  username: string;
  database: string;
  authDatabase: string;
  tls: boolean;
  signIn: DbSignIn;
  runAs: string;
  container: string;
  hasSavedPassword: boolean;
}

/** One key that opens an account on a server. */
export interface Holder {
  fingerprint: string;
  algorithm: string;
  bits: number | null;
  comment: string;
  /** Such as from="10.0.0.*". */
  limits: string;
  /** Every certificate it has signed gets in. */
  authority: boolean;
  lastUsed: number | null;
  lastFrom: string | null;
  line: string;
}

/** Who can sign in to an account with a key, as last seen on the server. */
export interface Access {
  hostId: string;
  profileId: string;
  checkedAt: number;
  keys: Holder[];
  used: string | null;
  elsewhere: string[];
  /** How far back the server's log goes, if it can be read. */
  logSince: number | null;
}

/** Which saved password to show or copy. */
export type SecretOf =
  | { of: "login" | "sudo"; hostId: string; profileId: string }
  | { of: "user"; hostId: string; profileId: string; user: string }
  | { of: "database"; id: string };

export interface SavedCommand {
  id: string;
  name: string;
  command: string;
}

export interface OpenTab {
  hostId: string;
  profileId: string;
}

export interface HistoryEntry {
  id: string;
  hostId: string;
  profileId: string;
  keyId: string | null;
  startedAt: number;
  endedAt: number | null;
  ok: boolean;
  message: string | null;
  openedIn: string | null;
}

export interface Snapshot {
  hosts: Host[];
  keys: Key[];
  workspaces: Workspace[];
  settings: Settings;
  history: HistoryEntry[];
  agentRunning: boolean;
  canShare: boolean;
  canTouchId: boolean;
  canUpdate: boolean;
  forwards: Forward[];
  commands: SavedCommand[];
  databases: SavedDatabase[];
  access: Access[];
  approvedPrograms: string[];
  /** Certificates that the user has said yes to. */
  certificates: { hostname: string; port: number; fingerprint: string }[];
  openTabs: OpenTab[];
  terminals: { id: string; name: string }[];
  sshDir: string;
  localUser: string;
  computerName: string;
  notice: string | null;
  version: string;
}

export interface ConfigItem {
  alias: string;
  hostname: string;
  port: number;
  username: string;
  identityFiles: string[];
  proxyJump: string[];
  notes: string[];
  state: "new" | "imported" | "changed" | "ignored";
}

export interface ConfigStatus {
  path: string;
  exists: boolean;
  items: ConfigItem[];
  problems: string[];
}

export interface AppError {
  code: string;
  message: string;
  hint?: string;
}

export interface KnownKey {
  algorithm: string;
  fingerprint: string;
  file: string;
  line: number;
}

export type Question =
  | { kind: "hostKey"; host: string; port: number; algorithm: string; fingerprint: string; status: "unknown" | "otherTypes" | "changed"; known: KnownKey[] }
  | { kind: "certificate"; host: string; port: number; fingerprint: string; known: string | null; why: string }
  | { kind: "password"; username: string; host: string; reason: string | null; canSave: boolean }
  | { kind: "passphrase"; keyName: string; path: string; reason: string | null; canSave: boolean }
  | { kind: "interactive"; username: string; host: string; name: string; instructions: string; fields: { label: string; visible: boolean }[]; reason: string | null; canSave: boolean };

export type Answer =
  | { kind: "cancel" }
  | { kind: "trust" }
  | { kind: "trustOnce" }
  | { kind: "secret"; value: string; remember: boolean }
  | { kind: "interactive"; values: string[]; remember: boolean };

export type Stage = "resolving" | "connecting" | "verifying" | "authenticating" | "openingShell";

export interface ConnectionInfo {
  serverVersion: string;
  keyExchange: string;
  cipher: string;
  hostKeyAlgorithm: string;
  hostKeyFingerprint: string;
  vouchedBy: string | null;
  signedInWith: string;
  keyFingerprint: string | null;
  hops: number;
  /** The IP address, if no other machine is in between. */
  address: string | null;
}

export interface FileEntry {
  name: string;
  kind: "folder" | "file" | "other";
  link: boolean;
  size: number;
  /** Seconds since 1970. */
  modified: number | null;
  /** As ls shows it, for example rwxr-xr-x. */
  mode: string;
  /** The name is not valid text, so it cannot be used from here. */
  odd: boolean;
  /** Begins with a dot, or Windows hides it. */
  hidden: boolean;
}

export interface Listing {
  path: string;
  entries: FileEntry[];
  cut: boolean;
}

export interface Transfer {
  id: string;
  name: string;
  /** It goes to a server. Otherwise it comes to this computer. */
  upload: boolean;
  /** The names of the two places. Empty for this computer. */
  from: string;
  to: string;
  /** The folder it goes into. */
  dir: string;
  state: "counting" | "running" | "done" | "failed" | "cancelled";
  files: number;
  done: number;
  total: number;
  /** Bytes in a second, lately. */
  rate: number;
  note: string | null;
}

export interface Stats {
  cores: number;
  cpu: number | null;
  load: [number, number, number];
  uptimeSecs: number;
  memoryUsed: number;
  memoryTotal: number;
  swapUsed: number;
  swapTotal: number;
  netIn: number | null;
  netOut: number | null;
  disks: { mount: string; used: number; total: number }[];
  gpus: Gpu[];
  /** The user's own programs that have run for a while. Null if the server did not say. */
  programs: { pid: number; secs: number; percent: number; command: string }[] | null;
}

export interface Gpu {
  index: number;
  name: string;
  percent: number | null;
  memoryUsed: number | null;
  memoryTotal: number | null;
  degrees: number | null;
}

export interface Container {
  id: string;
  name: string;
  image: string;
  running: boolean;
  status: string;
  ports: string;
}

export interface ForwardStatus {
  open: number;
  total: number;
  problem: string | null;
}

/** What a session is for. */
export type Purpose =
  | { kind: "shell" }
  | { kind: "local" }
  | { kind: "container"; id: string; logs: boolean }
  | { kind: "run"; command: string }
  | { kind: "files" }
  | { kind: "filesAs"; user: string; via: Via }
  | { kind: "stats"; every?: number }
  | { kind: "database"; id: string }
  | { kind: "forward"; id: string }
  | { kind: "access"; remove?: string; restore?: string }
  | { kind: "install"; keyId: string; replaces?: string };

export type SessionEvent =
  | { type: "stage"; stage: Stage; hop: number; hops: number; label: string }
  | { type: "prompt"; id: string; question: Question }
  | { type: "promptClosed"; id: string }
  | { type: "banner"; text: string }
  | { type: "notice"; message: string }
  | { type: "connected"; info: ConnectionInfo }
  | { type: "transfer"; transfer: Transfer }
  | { type: "forward"; status: ForwardStatus }
  | { type: "stats"; stats: Stats }
  | { type: "access"; access: Access }
  | { type: "installed"; added: boolean; removed: number }
  | { type: "closed"; exitStatus: number | null; byUser: boolean }
  | { type: "failed"; error: AppError; wasConnected: boolean };

export interface ImportCandidate {
  token: string;
  fileName: string;
  folder: string;
  isPrivate: boolean;
  encrypted: boolean;
  algorithm: string | null;
  bits: number | null;
  fingerprint: string | null;
  comment: string;
  alreadyKnown: string | null;
  inSshDir: boolean;
}

export interface Probe {
  hostId: string;
  reachable: boolean;
  millis: number | null;
  message: string | null;
}

/** Something let go over the window: files to upload, or a key to import. */
export interface Dropped {
  token: string;
  names: string[];
  key?: ImportCandidate;
  error?: AppError;
  /** Where on the page. */
  at?: { x: number; y: number } | null;
}

/** A version of Patchbay on GitHub that is newer than this one. */
export interface Release {
  version: string;
  url: string;
}
