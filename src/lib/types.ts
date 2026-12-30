// Mirrors crates/patchbay-core/src/model.rs and the types around it.

export type AuthMethod = "key" | "agent" | "password";

export type Jump =
  | { kind: "host"; hostId: string; profileId: string | null }
  | { kind: "address"; hostname: string; port: number; username: string | null };

export interface Advanced {
  connectTimeoutSecs: number;
  keepaliveSecs: number;
  term: string;
  startupCommand: string;
  env: { name: string; value: string }[];
}

export interface Profile {
  id: string;
  name: string;
  hostname: string;
  port: number;
  username: string;
  auth: AuthMethod;
  keyId: string | null;
  jumps: Jump[];
  advanced: Advanced;
  hasSavedPassword: boolean;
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
  copyOnSelect: boolean;
  optionAsMeta: boolean;
}

export interface Settings {
  theme: "system" | "light" | "dark";
  terminal: TerminalSettings;
  confirmClose: boolean;
  openIn: string;
  watchSshConfig: boolean;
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
  signedInWith: string;
  hops: number;
}

export type SessionEvent =
  | { type: "stage"; stage: Stage; hop: number; hops: number; label: string }
  | { type: "prompt"; id: string; question: Question }
  | { type: "promptClosed"; id: string }
  | { type: "banner"; text: string }
  | { type: "notice"; message: string }
  | { type: "connected"; info: ConnectionInfo }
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
