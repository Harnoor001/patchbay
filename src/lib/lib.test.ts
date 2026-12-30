import { asksPassword } from "./sudo";
import { describe, expect, it } from "vitest";
import { ago, duration, list } from "./format";
import { NO_FILTERS, address, byUse, filterHosts, rank, statusOf } from "./hosts";
import { baseName, commandFor, tilde } from "./platform";
import { parseDestination, parsePasted } from "./sshCommand";
import { advice } from "./keyAdvice";
import { type Layout, panes, place, resize, split, without } from "./layout";
import { isReport, memory, plainText, quote, size } from "./text";
import type { Host, Profile } from "./types";

const profile = (p: Partial<Profile>): Profile => ({
  id: "p", name: "Direct", hostname: "h", port: 22, username: "u", auth: "key", keyId: null, jumps: [], proxyCommand: "", hasSavedPassword: false,
  advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm", startupCommand: "", env: [], tmux: false, forwardAgent: false, forwardX11: false }, ...p,
});
const host = (h: Partial<Host>): Host => ({
  id: h.name ?? "x", name: "x", description: "", notes: "", tags: [], workspaceId: null, pinned: false, profiles: [profile({})],
  defaultProfileId: "p", createdAt: 0, updatedAt: 0, lastConnectedAt: null, lastResult: null, configOrigin: null, ...h,
});

describe("pasted addresses", () => {
  it("reads a full command", () => {
    expect(parsePasted('ssh -i "~/.ssh/lab dgx" -p2222 -J ops@gate,hop:2200 -o Foo=bar -v ubuntu@dgx.example.edu uptime -p 9')).toEqual({
      identityFile: "~/.ssh/lab dgx", port: 2222, username: "ubuntu", hostname: "dgx.example.edu",
      jumps: [{ hostname: "gate", port: 22, username: "ops" }, { hostname: "hop", port: 2200, username: null }],
    });
    expect(parsePasted("ssh -l root 10.0.0.4")).toEqual({ username: "root", hostname: "10.0.0.4" });
  });
  it("reads short forms and leaves plain names alone", () => {
    expect(parsePasted("me@box:2200")).toEqual({ hostname: "box", port: 2200, username: "me" });
    expect(parsePasted("ssh://me@box/")).toEqual({ hostname: "box", port: 22, username: "me" });
    for (const s of ["box", "10.0.0.4", "::1", "ssh ", ""]) expect(parsePasted(s)).toBeNull();
  });
  it("handles IPv6 and rubbish", () => {
    expect(parseDestination("[::1]:22")).toEqual({ hostname: "::1", port: 22, username: null });
    expect(parseDestination("fe80::1")).toEqual({ hostname: "fe80::1", port: 22, username: null });
    for (const s of ["a:b", "a:99999", "a b", ""]) expect(parseDestination(s)).toBeNull();
  });
});

describe("hosts", () => {
  const hosts = [
    host({ name: "DGX H100", tags: ["gpu", "lab"], description: "Research server" }),
    host({ name: "VPS", profiles: [profile({ auth: "password", hostname: "vps.example" })], lastResult: { ok: false, at: 1, message: "no" } }),
  ];
  const names = (f: object) => filterHosts(hosts, { ...NO_FILTERS, ...f }, [], [], { VPS: "connected" }).map((h) => h.name);
  it("filters", () => {
    expect(names({ text: "research dgx" })).toEqual(["DGX H100"]);
    expect(names({ text: "vps.exa" })).toEqual(["VPS"]);
    expect(names({ tags: ["gpu", "lab"] })).toEqual(["DGX H100"]);
    expect(names({ auth: "password" })).toEqual(["VPS"]);
    expect(names({ status: "connected" })).toEqual(["VPS"]);
    expect(names({ status: "never" })).toEqual(["DGX H100"]);
  });
  it("knows a host's status", () => {
    expect(statusOf(hosts[1], {})).toBe("failed");
    expect(statusOf(host({ lastConnectedAt: 5, lastResult: { ok: true, at: 5, message: null } }), {})).toBe("idle");
  });
  it("orders and ranks", () => {
    expect([host({ name: "b" }), host({ name: "a" }), host({ name: "z", pinned: true })].sort(byUse).map((h) => h.name)).toEqual(["z", "a", "b"]);
    expect([rank("DGX H100", "dg"), rank("DGX H100", "h1"), rank("DGX H100", "00"), rank("DGX", "q")]).toEqual([3, 2, 1, 0]);
  });
  it("writes addresses", () => {
    expect(address(profile({ hostname: "::1", port: 23 }))).toBe("u@[::1]:23");
    expect(address(profile({}))).toBe("u@h");
  });
});

describe("words", () => {
  it("tells time", () => {
    const now = new Date(2026, 5, 10, 15, 0).getTime();
    expect(ago(null, now)).toBe("Never");
    expect(ago(now - 5 * 60_000, now)).toBe("5 min ago");
    expect(ago(now - 3 * 3_600_000, now)).toBe("3 h ago");
    expect(ago(now - 20 * 3_600_000, now)).toBe("Yesterday");
    expect(ago(new Date(2025, 0, 2).getTime(), now)).toBe("2 Jan 2025");
    expect([duration(4000), duration(125_000), duration(3_700_000)]).toEqual(["4 s", "2 min", "1 h 1 min"]);
    expect(list(["a", "b", "c"])).toBe("a, b and c");
  });
});

describe("systems", () => {
  const press = (key: string, held = "", code = "") => ({
    key, code, ctrlKey: held.includes("ctrl"), shiftKey: held.includes("shift"), altKey: held.includes("alt"), metaKey: held.includes("cmd"),
  });
  it("uses Command on a Mac and leaves Ctrl to the shell", () => {
    const mac = (...a: Parameters<typeof press>) => commandFor(press(...a), true);
    expect([mac("k", "cmd"), mac("=", "cmd"), mac("+", "cmd shift"), mac("3", "cmd"), mac("Tab", "ctrl")]).toEqual(["palette", "zoom-in", "zoom-in", "tab-3", "next-tab"]);
    expect([mac("d", "cmd"), mac("D", "cmd shift"), mac("]", "cmd"), mac("}", "cmd shift"), mac("\u0131", "cmd alt", "KeyI")]).toEqual(["split-right", "split-down", "next-pane", "next-tab", "type-in-all"]);
    expect([mac("k", "ctrl"), mac("K", "ctrl shift"), mac("K", "cmd shift"), mac("k", "cmd alt", "KeyK"), mac("k")]).toEqual([null, null, null, null, null]);
  });
  it("uses Ctrl+Shift elsewhere, and never takes a key a shell understands", () => {
    const pc = (...a: Parameters<typeof press>) => commandFor(press(...a), false);
    expect([pc("K", "ctrl shift"), pc("G", "ctrl shift"), pc("}", "ctrl shift"), pc("Tab", "ctrl shift")]).toEqual(["palette", "new-key", "next-tab", "previous-tab"]);
    expect([pc(",", "ctrl"), pc("-", "ctrl"), pc("+", "ctrl shift"), pc("2", "ctrl alt", "Digit2")]).toEqual(["settings", "zoom-out", "zoom-in", "tab-2"]);
    expect([pc("D", "ctrl shift"), pc("E", "ctrl shift"), pc("ArrowRight", "ctrl alt", "ArrowRight"), pc("I", "ctrl alt shift", "KeyI"), pc("Enter", "ctrl shift")]).toEqual(["split-right", "split-down", "next-pane", "type-in-all", "enter-password"]);
    // Ctrl with a letter, Ctrl+_ (undo), Ctrl+^ (leave a switch console), AltGr and the Windows key.
    const shell: Parameters<typeof press>[] = [["r", "ctrl"], ["c", "ctrl"], ["d", "ctrl"], ["w", "ctrl"], ["Enter", "ctrl"], ["_", "ctrl shift"], ["^", "ctrl shift", "Digit6"], ["@", "", "Digit2"], ["k", "cmd"], ["ArrowUp", "ctrl shift"], ["ArrowRight", "ctrl"]];
    for (const p of shell) expect(pc(...p), p.join(" ")).toBeNull();
  });
  it("reads paths written either way", () => {
    expect([baseName("C:\\Users\\me\\.ssh\\id_rsa"), baseName("~/.ssh/id_rsa"), baseName("id_rsa")]).toEqual(["id_rsa", "id_rsa", "id_rsa"]);
    expect(tilde("C:\\Users\\me\\.ssh\\id_rsa", "C:\\Users\\me\\.ssh")).toBe("~\\.ssh\\id_rsa");
    expect(tilde("/Users/me/.ssh", "/Users/me/.ssh")).toBe("~/.ssh");
    expect(tilde("/Users/mel/key", "/Users/me/.ssh")).toBe("/Users/mel/key");
    expect(tilde("/keys/a", "")).toBe("/keys/a");
  });
});

describe("panes", () => {
  const two = split("a", "a", "b", "row");
  const three = split(two, "a", "c", "column");
  it("splits beside the right pane and reads in order", () => {
    expect(panes(three)).toEqual(["a", "c", "b"]);
    const { boxes, dividers } = place(three);
    expect(boxes).toEqual({ a: { x: 0, y: 0, w: 0.5, h: 0.5 }, c: { x: 0, y: 0.5, w: 0.5, h: 0.5 }, b: { x: 0.5, y: 0, w: 0.5, h: 1 } });
    expect(dividers.map((d) => [d.path, d.dir])).toEqual([["", "row"], ["a", "column"]]);
  });
  it("gives the space of a closed pane to its neighbour", () => {
    expect(without(three, "b")).toEqual({ dir: "column", at: 0.5, a: "a", b: "c" });
    expect(without(two, "a")).toBe("b");
    expect(without("a", "a")).toBeNull();
    expect(without(two, "x")).toEqual(two);
  });
  it("moves one divider and never closes a pane by accident", () => {
    const moved = resize(three, "a", 0.7) as Exclude<Layout, string>;
    expect([moved.at, (moved.a as Exclude<Layout, string>).at]).toEqual([0.5, 0.7]);
    expect((resize(two, "", 0) as Exclude<Layout, string>).at).toBeGreaterThan(0.1);
    expect((resize(two, "", 2) as Exclude<Layout, string>).at).toBeLessThan(0.9);
  });
});

describe("output and paths", () => {
  it("takes terminal codes out", () => {
    expect(plainText("\x1b[1;31mred\x1b[0m\r\n\x1b]0;title\x07ok")).toBe("red\nok");
    expect(plainText(" 10%\r 50%\r100%\n")).toBe("100%\n");
  });
  it("tells what was typed from what the terminal answers", () => {
    for (const r of ["\x1b[?1;2c", "\x1b[12;40R", "\x1b[I", "\x1b[<0;3;4M", "\x1b]11;rgb:00/00/00\x07"]) expect(isReport(r), JSON.stringify(r)).toBe(true);
    for (const t of ["a", "\r", "\x1b", "\x1b[A", "\x1bOP", "\x1b[3~", "\x1b[200~text\x1b[201~"]) expect(isReport(t), JSON.stringify(t)).toBe(false);
  });
  it("quotes paths so a shell reads them as one word", () => {
    expect(quote("/data/run-1.txt")).toBe("/data/run-1.txt");
    expect(quote("it's $(id)")).toBe("'it'\\''s $(id)'");
    expect(quote("a\nb")).toBe("'a\nb'");
  });
  it("writes sizes", () => {
    expect([0, 1, 999, 1000, 1_300_000, 25_000_000].map(size)).toEqual(["0 bytes", "1 byte", "999 bytes", "1 KB", "1.3 MB", "25 MB"]);
    expect([80 * 1024 ** 3, 1.5 * 1024 ** 4].map(memory)).toEqual(["80 GB", "1.5 TB"]);
  });
});

describe("key advice", () => {
  const now = Date.UTC(2026, 11, 30);
  const key = (k: object) => advice({ algorithm: "Ed25519", bits: null, createdAt: null, hardware: false, ...k } as never, now);
  it("speaks up only when there is something to say", () => {
    expect(key({ createdAt: Date.UTC(2025, 0, 1) })).toBeNull();
    expect(key({ algorithm: "RSA", bits: 3072 })).toBeNull();
    expect(key({ algorithm: "RSA", bits: 1024 })).toMatchObject({ short: "Too weak", weak: true });
    expect(key({ algorithm: "DSA" })).toMatchObject({ weak: true });
    expect(key({ createdAt: Date.UTC(2021, 0, 1) })).toMatchObject({ short: "5 years old", weak: false });
    expect(key({ createdAt: Date.UTC(2021, 0, 1), hardware: true })).toBeNull();
  });
});

it("knows a prompt for the user's own password from any other", () => {
  const asks = (line: string, after = "") => asksPassword(line, after, "ada");
  for (const yes of [
    "[sudo] password for ada: ", "[sudo] Passwort f\u00fcr ada: ", "[sudo] Mot de passe de ada\u00a0: ", "[sudo] ada \u7684\u5bc6\u7801\uff1a", "[sudo: authenticate] Password: ",
    "Password:", "Password: ", "doas (ada@web) password: ", "left pane \u2502[sudo] password for ada: ",
  ]) expect(asks(yes), yes).toBe(true);
  expect(asks("[sudo] password for ada: ", "   \u2502 other pane")).toBe(true);
  for (const no of [
    "", "ada@web:~$ ", "ada@inner's password: ", "(ada@inner) Password: ", "[sudo] password for root: ", "[sudo] password for adam: ", "[sudo] password for ada: ***",
    "Enter password: ", "Enter passphrase for key '/home/ada/.ssh/id': ", "New password: ", "Username for 'https://github.com': ", "ada@web:~$ echo Password:",
  ]) expect(asks(no), no).toBe(false);
  expect(asks("[sudo] password for ada:", " x")).toBe(false);
});
