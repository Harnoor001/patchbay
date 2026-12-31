import { callIt, inOrder, mine, seenOn } from "./access";
import { asksPassword } from "./sudo";
import { describe, expect, it } from "vitest";
import { ago, duration, list } from "./format";
import { address, byUse, filterHosts, hasFiles, isOpen, lineCode, NO_FILTERS, rank, speaksSsh, statusOf } from "./hosts";
import { baseName, commandFor, pathHere, tilde } from "./platform";
import { parseDestination, parsePasted } from "./sshCommand";
import { advice } from "./keyAdvice";
import { type Layout, panes, place, resize, split, without } from "./layout";
import { isReport, memory, plainText, quote, size } from "./text";
import { Doing, brief, isPrompt, samePrompt } from "../terminal/doing";
import { type Watch, judge, nothingSeen } from "./watch";
import type { Access, Holder, Host, Key, Profile, Stats } from "./types";

const profile = (p: Partial<Profile>): Profile => ({
  id: "p", name: "Direct", protocol: "ssh", hostname: "h", port: 22, username: "u", auth: "key", keyId: null, jumps: [], proxyCommand: "", hasSavedPassword: false, hasSavedSudo: false, lastAddress: null, users: [],
  advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm", startupCommand: "", env: [], tmux: false, forwardAgent: false, forwardX11: false },
  line: { speed: 115_200, dataBits: 8, parity: "none", stopBits: 1, flow: "none" }, encryption: "tls", ...p,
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
  it("reads telnet commands", () => {
    expect(parsePasted("telnet switch")).toEqual({ protocol: "telnet", hostname: "switch", port: 23, username: undefined });
    expect(parsePasted("telnet -l ada 10.0.0.9 2323")).toEqual({ protocol: "telnet", hostname: "10.0.0.9", port: 2323, username: "ada" });
    expect(parsePasted("telnet://switch:22/")).toEqual({ protocol: "telnet", hostname: "switch", port: 22, username: undefined });
    for (const s of ["telnet", "telnet ", "telnet switch x", "telnet.example.edu"]) expect(parsePasted(s)).toBeNull();
  });
  it("reads links to files", () => {
    expect(parsePasted("ftp://files.example.edu/pub/a b.txt")).toEqual({ protocol: "ftp", hostname: "files.example.edu", port: 21, username: undefined });
    expect(parsePasted("ftps://ada@files.example.edu")).toEqual({ protocol: "ftp", encryption: "fromTheStart", hostname: "files.example.edu", port: 990, username: "ada" });
    expect(parsePasted("FTP://ada%40lab:p%3Aq:r@[::1]:22/")).toEqual({ protocol: "ftp", hostname: "::1", port: 22, username: "ada@lab", password: "p:q:r" });
    expect(parsePasted("ftp://ada:100%@files")?.password).toBe("100%");
    expect(parsePasted("sftp://ada@files:2222/home")).toEqual({ protocol: "ssh", hostname: "files", port: 2222, username: "ada" });
    for (const s of ["ftp://", "ftp:///pub", "sftps://x", "ftp.example.edu"]) expect(parsePasted(s)).toBeNull();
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
  it("tells Telnet and serial ports from SSH", () => {
    const telnet = profile({ protocol: "telnet", hostname: "switch", port: 23, username: "", auth: "password" });
    const serial = profile({ protocol: "serial", hostname: "/dev/cu.usbserial-110", port: 0, username: "", auth: "password", line: { speed: 9600, dataBits: 7, parity: "even", stopBits: 2, flow: "none" } });
    expect([telnet, { ...telnet, username: "ada", port: 2323 }, serial].map(address)).toEqual(["switch", "ada@switch:2323", "usbserial-110, 9600"]);
    expect(lineCode(serial)).toBe("7E2");
    const all = [host({ name: "a" }), host({ name: "b", profiles: [telnet] }), host({ name: "c", profiles: [serial] })];
    expect(all.map(speaksSsh)).toEqual([true, false, false]);
    const found = (f: object) => filterHosts(all, { ...NO_FILTERS, ...f }, [], [], {}).map((h) => h.name);
    expect([found({ text: "telnet" }), found({ text: "serial" }), found({ auth: "password" })]).toEqual([["b"], ["c"], []]);
  });
  it("knows what FTP can do", () => {
    const ftp = profile({ protocol: "ftp", hostname: "files", port: 21, username: "", auth: "password" });
    const start = { ...ftp, encryption: "fromTheStart" as const, port: 990 };
    expect([ftp, start, { ...ftp, port: 990 }, { ...start, port: 21 }].map(address)).toEqual(["files", "files", "files:990", "files:21"]);
    expect([ftp, profile({}), profile({ protocol: "telnet" }), undefined].map(hasFiles)).toEqual([true, true, false, false]);
    expect([ftp, start, { ...ftp, encryption: "off" as const }, profile({ encryption: "off" }), profile({ protocol: "telnet" })].map(isOpen)).toEqual([false, false, true, false, true]);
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
    expect(["/", "/C:", "/C:/Users/me", "/\\\\nas\\media/films"].map((p) => pathHere(p, true))).toEqual(["This PC", "C:\\", "C:\\Users\\me", "\\\\nas\\media\\films"]);
    expect(pathHere("/Users/me", false)).toBe("/Users/me");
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

describe("who can get in", () => {
  const keys = [{ id: "k", name: "work", fingerprint: "SHA256:me" }] as Key[];
  const k = (fingerprint: string, comment = "", lastUsed: number | null = null) => ({ fingerprint, comment, lastUsed, authority: false }) as Holder;
  it("puts strangers first, and the ones seen last before the others", () => {
    const all = [k("SHA256:me", "ada@mac", 9), k("SHA256:b", "bob"), k("SHA256:c", "cy", 5), k("SHA256:d")];
    expect(inOrder(all, keys).map((x) => callIt(x, keys))).toEqual(["cy", "A key without a name", "bob", "work"]);
    expect(mine(all[1], keys)).toBeUndefined();
  });
  it("knows where a key was seen, for the account a host signs in to", () => {
    const hosts = [host({ name: "a" }), host({ name: "b" })];
    const seen = (hostId: string, profileId: string) => ({ hostId, profileId, keys: [k("SHA256:b")] }) as unknown as Access;
    expect(seenOn("SHA256:b", hosts, [seen("a", "p"), seen("b", "other")]).map((h) => h.name)).toEqual(["a"]);
  });
});

describe("noticing that a command is done", () => {
  /** A terminal that prints what it is given and echoes what is typed. */
  const terminal = () => {
    let lines = [""];
    let time = 0;
    const doing = new Doing({ before: () => lines.at(-1)!, above: (n) => [...lines].reverse().slice(0, n) }, () => time);
    const print = (s: string) => {
      const parts = s.split("\n");
      lines = [...lines.slice(0, -1), lines.at(-1)! + parts[0], ...parts.slice(1)];
      doing.heard();
    };
    return {
      doing, print,
      wait: (s: number) => void (time += s * 1000),
      type: (s: string, echo = true) => {
        for (const c of s) {
          doing.typed(c);
          if (c === "\r") print("\n");
          else if (echo) print(c);
        }
      },
    };
  };

  it("knows a prompt when it sees one", () => {
    for (const yes of ["ada@web:~$ ", "root@web:/# ", "web% ", "node3% ", "\u276f ", "\u279c  ~ git:(main) ", "\u279c  repo git:(main) \u2717 ", ">>> ", "mysql> ", "In [3]: ", "(base) ada@web:~$ ", " ~/x \ue0b0 "]) expect(isPrompt(yes), yes).toBe(true);
    for (const no of ["", "   ", "Password: ", "Epoch 3/100: loss 0.2", "Epoch 2 45%", "[100%", "12.5 %", "Continue? [Y/n] ", "ada@web:~$ make"]) expect(isPrompt(no), no).toBe(false);
  });
  it("knows the same prompt in another folder, but not on another server", () => {
    expect(samePrompt("ada@web:~$ ", "ada@web:/srv/app$ ")).toBe(true);
    expect(samePrompt("[12:01:59] ~ $ ", "[14:33:01] ~ $ ")).toBe(true);
    expect(samePrompt("\u279c  a git:(main) ", "\u279c  b ")).toBe(true);
    expect(samePrompt("ada@web:~$ ", "ada@db:~$ ")).toBe(false);
    expect(samePrompt("ada@web:~$ ", "ada@web:~# ")).toBe(false);
    expect(samePrompt("$ ", ">>> ")).toBe(false);
    expect(samePrompt("web% ", "Downloading 45%")).toBe(false);
  });
  it("says what ran and for how long", () => {
    const t = terminal();
    t.print("ada@web:~$ ");
    t.type("python train.py --lr 0.1\r");
    expect(t.doing.rest()).toBeNull();
    t.wait(50);
    t.print("Epoch 1\nEpoch 2 45%");
    expect(t.doing.current()?.command).toBe("python train.py --lr 0.1");
    expect(t.doing.rest()).toBeNull();
    t.wait(50);
    t.print("\nada@web:~/runs$ ");
    t.wait(9);
    expect(t.doing.rest()).toEqual({ command: "python train.py --lr 0.1", took: 100_000, asked: false, status: null });
    expect([t.doing.rest(), t.doing.current(), t.doing.busy]).toEqual([null, null, false]);
  });
  it("does not take the old prompt for the new one", () => {
    const t = terminal();
    t.print("$ ");
    // Pasted at once, and the server has not echoed it yet.
    t.doing.typed("sleep 40\r");
    expect(t.doing.rest()).toBeNull();
    for (const piece of ["sl", "eep ", "40", "\n"]) t.print(piece);
    expect(t.doing.rest()).toBeNull();
    t.wait(40);
    t.print("$ ");
    expect(t.doing.rest()).toMatchObject({ command: "sleep 40", took: 40_000 });
  });
  it("follows into another server, and answers to questions change nothing", () => {
    const t = terminal();
    t.print("ada@web:~$ ");
    t.type("ssh db\r");
    t.print("Password: ");
    t.type("secret\r", false);
    t.print("ada@db:~$ ");
    expect(t.doing.rest()).toBeNull();
    t.type("sudo apt upgrade\r");
    t.print("Continue? [Y/n] ");
    t.type("y\r");
    t.wait(60);
    t.print("done\nada@db:~$ ");
    expect(t.doing.rest()).toMatchObject({ command: "sudo apt upgrade", took: 60_000 });
    t.type("exit\r");
    t.print("ada@web:~$ ");
    expect(t.doing.rest()).toMatchObject({ command: "ssh db" });
    expect(t.doing.busy).toBe(false);
  });
  it("tells about a short one if asked, and how it went if the shell says so", () => {
    const t = terminal();
    t.print("$ ");
    t.type("make\r");
    t.doing.ask(true);
    t.doing.ended(2);
    t.print("$ ");
    expect(t.doing.rest()).toMatchObject({ asked: true, status: 2 });
  });
  it("names a command without its options and secrets", () => {
    const cases: [string, string][] = [
      ["python train.py --lr 0.1", "python train.py"], ["TOKEN=abc /usr/bin/python3 scripts/train.py x", "python3 train.py x"], ["sudo apt upgrade", "apt upgrade"], ["mysql -uroot -phunter2", "mysql"],
      ["curl -H 'Authorization: x' https://a", "curl"], ["git clone https://me:tok@host/x", "git clone"], ["make; ./run", "make"], ["sleep 3; echo x", "sleep 3"], ["make -j8 && ./run", "make"], ["export KEY=abc", "export"], ["", "The command"], ["(sleep 3)", "The command"],
    ];
    for (const [from, to] of cases) expect(brief(from), from).toBe(to);
  });
});

describe("watching a server", () => {
  const gpu = (index: number, percent: number, memoryUsed: number) => ({ index, name: "NVIDIA H100", percent, memoryUsed, memoryTotal: 80 * 1024 ** 3, degrees: 40 });
  const s = (x: Partial<Stats>) => ({ gpus: [], disks: [], programs: null, ...x }) as unknown as Stats;
  const w = (x: Partial<Watch>): Watch => ({ profileId: "p", gpu: false, disk: false, programs: [], ...x });
  const G = 1024 ** 3;
  it("waits until a GPU has rested for a while, and tells once", () => {
    const seen = nothingSeen();
    const look = (a: number, now = w({ gpu: true })) => judge("dgx", now, seen, s({ gpus: [gpu(0, a, a ? 40 * G : 0), gpu(1, 0, 0)] }));
    expect(look(90).notes).toEqual([]);
    for (const a of [0, 0, 0, 50, 0, 0, 0]) expect(look(a).notes).toEqual([]);
    const { notes, next } = look(0);
    expect(notes).toEqual([{ title: "GPU 0 on dgx is free", body: "H100 with 80 GB of memory. Nothing has used it for a minute." }]);
    expect(next.gpu).toBe(false);
  });
  it("tells about a disk once, and again after there was room", () => {
    const seen = nothingSeen();
    const look = (used: number) => judge("dgx", w({ disk: true }), seen, s({ disks: [{ mount: "/data", used: used * G, total: 1000 * G }] })).notes.length;
    expect([50, 940, 960, 970, 900, 960].map(look)).toEqual([0, 0, 1, 0, 0, 1]);
    // One that was full from the start is no news.
    expect(judge("dgx", w({ disk: true }), nothingSeen(), s({ disks: [{ mount: "/", used: 99, total: 100 }] })).notes).toEqual([]);
  });
  it("tells when a program has ended, but not when the server did not say", () => {
    const want = w({ programs: [{ pid: 7, name: "python train.py", secs: 3600 }] });
    const p = (pid: number, secs: number) => ({ pid, secs, percent: 1, command: "x" });
    expect(judge("dgx", want, nothingSeen(), s({})).next.programs).toHaveLength(1);
    expect(judge("dgx", want, nothingSeen(), s({ programs: [p(7, 7300)] })).next.programs).toEqual([{ pid: 7, name: "python train.py", secs: 7300 }]);
    for (const programs of [[], [p(7, 60)], [p(8, 9000)]]) expect(judge("dgx", want, nothingSeen(), s({ programs })).notes).toEqual([{ title: "python train.py has ended", body: "On dgx, after 1 h 0 min." }]);
  });
});
