// Lets people paste what they already have: `user@host:22`, `ssh://…`, `ftp://…` or a whole ssh command.

export interface Parsed {
  protocol?: "ssh" | "ftp" | "telnet";
  encryption?: "fromTheStart";
  hostname?: string;
  username?: string;
  port?: number;
  /** Some links have it in them. */
  password?: string;
  identityFile?: string;
  jumps?: { hostname: string; port: number; username: string | null }[];
}

function words(s: string): string[] {
  return [...s.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
}

export function parseDestination(s: string): { hostname: string; port: number; username: string | null } | null {
  let rest = s.trim().replace(/^ssh:\/\//, "").replace(/\/+$/, "");
  let username: string | null = null;
  const at = rest.lastIndexOf("@");
  if (at > 0) {
    username = rest.slice(0, at);
    rest = rest.slice(at + 1);
  }
  let hostname = rest;
  let port = 22;
  const bracket = rest.match(/^\[([^\]]+)\](?::(\d+))?$/);
  if (bracket) {
    hostname = bracket[1];
    port = Number(bracket[2] ?? 22);
  } else if ((rest.match(/:/g) ?? []).length === 1) {
    const [h, p] = rest.split(":");
    if (!/^\d+$/.test(p)) return null;
    hostname = h;
    port = Number(p);
  }
  if (!hostname || /\s/.test(hostname) || port < 1 || port > 65535) return null;
  return { hostname, port, username };
}

// Options of ssh(1) that take a value, so it is not mistaken for the destination.
const TAKES_VALUE = new Set([..."BbcDEeFIiJLlmOoPpQRSWw"]);

/** telnet://switch:2323, or telnet -l ada switch 2323 */
function parseTelnet(t: string): Parsed | null {
  const url = t.startsWith("telnet://");
  const w = url ? [] : words(t).slice(1);
  const at = w.indexOf("-l");
  const user = at < 0 ? undefined : w.splice(at, 2)[1];
  const [where = "", port] = url ? [t.slice(9).replace(/\/$/, "")] : w.filter((x) => !x.startsWith("-"));
  const d = parseDestination(port ? `${where}:${port}` : where);
  if (!d) return null;
  return { protocol: "telnet", hostname: d.hostname, port: port || /:\d+$/.test(where) ? d.port : 23, username: user ?? d.username ?? undefined };
}

const plain = (s: string) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};

/** ftp://ada:secret@files.example.edu:2121/pub, as browsers and other programs write it. */
function parseLink(t: string): Parsed | null {
  const [, kind, rest] = t.match(/^(s?ftps?):\/\/([^/?#]*)/i) ?? [];
  if (!rest || /^sftps$/i.test(kind)) return null;
  const at = rest.lastIndexOf("@");
  const [user = "", ...secret] = at < 0 ? [] : rest.slice(0, at).split(":");
  const where = rest.slice(at + 1);
  const d = parseDestination(where);
  if (!d) return null;
  const k = kind.toLowerCase();
  const usual = k === "sftp" ? 22 : k === "ftps" ? 990 : 21;
  return {
    protocol: k === "sftp" ? "ssh" : "ftp",
    ...(k === "ftps" && { encryption: "fromTheStart" as const }),
    hostname: d.hostname,
    port: /:\d+$/.test(where) ? d.port : usual,
    username: plain(user) || undefined,
    ...(secret.length && { password: plain(secret.join(":")) }),
  };
}

/** Returns null unless the text says more than a plain hostname would. */
export function parsePasted(text: string): Parsed | null {
  const t = text.trim();
  if (/^telnet(:\/\/|\s)/.test(t)) return parseTelnet(t);
  if (/^s?ftps?:\/\//i.test(t)) return parseLink(t);
  if (!t.startsWith("ssh ")) {
    if (!t.includes("@") && !t.startsWith("ssh://") && !/^[^:]+:\d+$/.test(t)) return null;
    const d = parseDestination(t);
    return d && { hostname: d.hostname, port: d.port, username: d.username ?? undefined };
  }
  const out: Parsed = {};
  const w = words(t).slice(1);
  for (let i = 0; i < w.length; i++) {
    const a = w[i];
    if (a.startsWith("-") && a.length > 1) {
      const flag = a[1];
      if (!TAKES_VALUE.has(flag)) continue;
      const value = a.length > 2 ? a.slice(2) : (w[++i] ?? "");
      if (flag === "p") out.port = Number(value) || undefined;
      if (flag === "l") out.username = value;
      if (flag === "i") out.identityFile = value;
      if (flag === "J") out.jumps = value.split(",").flatMap((j) => parseDestination(j) ?? []);
    } else if (!out.hostname) {
      const d = parseDestination(a);
      if (!d) return null;
      out.hostname = d.hostname;
      if (d.port !== 22) out.port ??= d.port;
      if (d.username) out.username ??= d.username;
    } else {
      break; // The remote command. Not used.
    }
  }
  return out.hostname ? out : null;
}
