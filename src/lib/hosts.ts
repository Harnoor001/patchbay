import type { AuthMethod, Encryption, Host, Key, Profile, Protocol, Workspace } from "./types";

export const defaultProfile = (h: Host): Profile =>
  h.profiles.find((p) => p.id === h.defaultProfileId) ?? h.profiles[0];

export const PROTOCOL_LABEL: Record<Protocol, string> = { ssh: "SSH", ftp: "FTP", telnet: "Telnet", serial: "Serial port" };
export const ENCRYPTION_LABEL: Record<Encryption, string> = { tls: "TLS", fromTheStart: "TLS from the start", off: "None" };

/** The port that needs no mention. */
export const usualPort = (p: Pick<Profile, "protocol" | "encryption">) =>
  ({ ssh: 22, ftp: p.encryption === "fromTheStart" ? 990 : 21, telnet: 23, serial: 0 })[p.protocol];
export const USUAL_PORTS = [0, 21, 22, 23, 990];

export const isSsh = (p?: Profile) => p?.protocol === "ssh";
/** Whether a click on this host leads to SSH. Status, commands, ports and databases need it. */
export const speaksSsh = (h: Host) => isSsh(defaultProfile(h));

export const isFtp = (p?: Profile) => p?.protocol === "ftp";
export const hasFiles = (p?: Profile) => isSsh(p) || isFtp(p);

/** Whether anyone on the way can read along. */
export const isOpen = (p?: Profile) => p?.protocol === "telnet" || (isFtp(p) && p!.encryption === "off");

/** /dev/cu.usbserial-110 is called usbserial-110. */
export const portName = (path: string) => path.replace(/^\/dev\/(cu\.)?/, "");

export function address(p: Profile): string {
  if (p.protocol === "serial") return `${portName(p.hostname)}, ${p.line.speed}`;
  const host = p.hostname.includes(":") ? `[${p.hostname}]` : p.hostname;
  return `${p.username && `${p.username}@`}${host}${p.port === usualPort(p) ? "" : `:${p.port}`}`;
}

/** As it is written on equipment: 8N1. */
export const lineCode = ({ line: l }: Profile) => `${l.dataBits}${l.parity[0].toUpperCase()}${l.stopBits}`;

export type Status = "connected" | "connecting" | "failed" | "idle" | "never";

export function statusOf(h: Host, live: Record<string, "connected" | "connecting">): Status {
  if (live[h.id]) return live[h.id];
  if (h.lastResult && !h.lastResult.ok) return "failed";
  return h.lastConnectedAt ? "idle" : "never";
}

export const STATUS_LABEL: Record<Status, string> = {
  connected: "Connected",
  connecting: "Connecting",
  failed: "Last attempt failed",
  idle: "Not connected",
  never: "Never connected",
};

export const AUTH_LABEL: Record<AuthMethod, string> = { key: "SSH key", agent: "SSH agent", password: "Password" };

function haystack(h: Host, keys: Key[], workspaces: Workspace[]): string {
  const used = h.profiles.map((p) => keys.find((k) => k.id === p.keyId)?.name ?? "");
  return [
    h.name,
    h.description,
    h.notes,
    ...h.tags,
    ...h.profiles.flatMap((p) => [p.name, p.hostname, p.username, address(p), isSsh(p) ? "" : PROTOCOL_LABEL[p.protocol]]),
    ...used,
    workspaces.find((w) => w.id === h.workspaceId)?.name ?? "",
  ]
    .join("\n")
    .toLowerCase();
}

export interface Filters {
  text: string;
  tags: string[];
  auth: AuthMethod | null;
  status: Status | null;
}

export const NO_FILTERS: Filters = { text: "", tags: [], auth: null, status: null };

export function filterHosts(
  hosts: Host[],
  f: Filters,
  keys: Key[],
  workspaces: Workspace[],
  live: Record<string, "connected" | "connecting">,
): Host[] {
  const words = f.text.toLowerCase().split(/\s+/).filter(Boolean);
  return hosts.filter((h) => {
    if (f.auth && !h.profiles.some((p) => isSsh(p) && p.auth === f.auth)) return false;
    if (f.status && statusOf(h, live) !== f.status) return false;
    if (!f.tags.every((t) => h.tags.includes(t))) return false;
    if (!words.length) return true;
    const text = haystack(h, keys, workspaces);
    return words.every((w) => text.includes(w));
  });
}

/** Best matches first: name starts with it, then a word starts with it, then anywhere. */
export function rank(name: string, query: string): number {
  const n = name.toLowerCase();
  const q = query.toLowerCase().trim();
  if (!q) return 0;
  if (n.startsWith(q)) return 3;
  if (n.split(/[\s\-_./]+/).some((w) => w.startsWith(q))) return 2;
  return n.includes(q) ? 1 : 0;
}

export const byUse = (a: Host, b: Host) =>
  Number(b.pinned) - Number(a.pinned) ||
  (b.lastConnectedAt ?? 0) - (a.lastConnectedAt ?? 0) ||
  a.name.localeCompare(b.name);

export function allTags(hosts: Host[]): string[] {
  return [...new Set(hosts.flatMap((h) => h.tags))].sort((a, b) => a.localeCompare(b));
}

export function hostsUsing(keyId: string, hosts: Host[]): { host: Host; profiles: Profile[] }[] {
  return hosts
    .map((host) => ({ host, profiles: host.profiles.filter((p) => p.auth === "key" && p.keyId === keyId) }))
    .filter((x) => x.profiles.length);
}
