// Connections and their terminals live outside React. A pane keeps its terminal, and its
// scrollback, when the user looks at another page and when the connection is made again.

import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import { asError, ipc } from "../lib/ipc";
import { hasFiles, isFtp, isSsh } from "../lib/hosts";
import { type Layout, panes, resize, split, without } from "../lib/layout";
import { Meter, placeOf, turn, waitAfter } from "../lib/link";
import { COMPUTER, commandFor, isMac } from "../lib/platform";
import { type Group, type PaneKind, type SideName, type Tab, attempt, choose, get, set, toast, toastError, uid, useStore } from "../lib/store";
import { asksPassword } from "../lib/sudo";
import { duration } from "../lib/format";
import { isReport } from "../lib/text";
import type { Purpose, SessionEvent, TerminalSettings, Transfer } from "../lib/types";
import { offer, tell } from "../lib/tell";
import { Doing, brief } from "./doing";
import { terminalColours } from "./themes";

export const DEFAULT_FONT = "Commit Mono";

const find = (id: string) => get().tabs.find((t) => t.id === id);
const patch = (id: string, change: Partial<Tab> | ((t: Tab) => Partial<Tab>)) =>
  set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...(typeof change === "function" ? change(t) : change) } : t)) }));

export const isTerminal = (t: { pane: PaneKind }) => t.pane.kind !== "files" && t.pane.kind !== "server";

export function terminalTheme(s: TerminalSettings): "dark" | "light" {
  if (s.theme !== "app") return s.theme;
  return get().look;
}

/** The colour of the key that a session signs in with. */
function cordOf(tabId: string) {
  const { snap } = get();
  const t = find(tabId);
  const p = snap?.hosts.find((h) => h.id === t?.hostId)?.profiles.find((x) => x.id === t?.profileId);
  const keyId = t?.keyId ?? (p?.auth === "key" ? p.keyId : null);
  return snap?.keys.find((k) => k.id === keyId)?.cord;
}

const colours = (s: TerminalSettings, tabId: string) => terminalColours(s.palette, terminalTheme(s), cordOf(tabId));
const fontStack = (s: TerminalSettings) => `${s.fontFamily ? `"${s.fontFamily.replace(/"/g, "")}", ` : ""}"${DEFAULT_FONT}", Menlo, "Cascadia Mono", Consolas, monospace`;

/** Sends keystrokes in order: one request at a time, joining whatever is typed meanwhile. */
class Writer {
  private queue = "";
  private busy = false;
  constructor(private id: string) {}
  async send(data: string) {
    this.queue += data;
    if (this.busy) return;
    this.busy = true;
    while (this.queue) {
      const next = this.queue;
      this.queue = "";
      try {
        await ipc.write(this.id, next);
      } catch {
        this.queue = ""; // The session has ended, and its own event says so.
      }
    }
    this.busy = false;
  }
}

function purposeOf(p: PaneKind): Purpose {
  if (p.kind === "container") return { kind: "container", id: p.id, logs: p.logs };
  if (p.kind === "database") return { kind: "database", id: p.id };
  if (p.kind === "files" && p.as) return { kind: "filesAs", ...p.as };
  return { kind: p.kind === "server" ? "stats" : p.kind };
}

/** The connection of one pane. */
export class Link {
  /** The engine's id. New for every connection attempt. */
  live: string | null = null;
  private signedIn: (() => void) | null = null;
  private timer = 0;

  constructor(readonly tabId: string) {}

  protected size() {
    return { cols: 80, rows: 24 };
  }
  protected starting(_id: string) {}
  protected data(_bytes: Uint8Array, _id: string) {}
  protected connected(_id: string) {}
  protected ended() {}
  protected said(_text: string) {}
  /** The connection broke, and nobody asked for that. */
  protected lost() {}

  /** Connects a pane that is on screen for the first time. */
  wake() {
    if (!this.live) void this.connect();
  }

  async connect(change: { keyId?: string } = {}, auto = false) {
    const tab = find(this.tabId);
    if (!tab || (this.live && tab.state !== "ended")) return;
    clearTimeout(this.timer);
    const id = uid();
    this.live = id;
    this.starting(id);
    patch(this.tabId, (t) => ({
      ...change, state: "connecting", stage: null, prompts: [], banner: null, info: null, error: null, exitStatus: null, byUser: false, resting: false, since: Date.now(),
      // While it reconnects by itself, whatever was on screen stays there.
      opened: auto && t.opened, again: auto && t.again ? { tries: t.again.tries, at: 0 } : null,
    }));
    const keyId = change.keyId ?? tab.keyId;
    const local = !tab.hostId;
    if (!local) {
      const done = await turn(placeOf({ ...tab, keyId }));
      // The pane may have been closed, or stopped, while another one was signing in.
      if (this.live !== id) return done();
      this.signedIn = done;
    }
    try {
      await ipc.openSession(
        { sessionId: id, ...(local ? {} : { hostId: tab.hostId, profileId: tab.profileId, keyId }), purpose: purposeOf(tab.pane), share: true, slot: tab.slot, ...this.size() },
        (e) => this.live === id && this.on(e, id),
        (b) => this.live === id && this.data(b, id),
      );
    } catch (e) {
      this.settle();
      patch(this.tabId, { state: "ended", error: asError(e), again: null });
    }
  }

  private settle() {
    this.signedIn?.();
    this.signedIn = null;
  }

  private on(e: SessionEvent, id: string) {
    switch (e.type) {
      case "stage":
        return patch(this.tabId, { stage: e });
      case "prompt":
        return patch(this.tabId, (t) => ({ prompts: [...t.prompts, { id: e.id, question: e.question }] }));
      case "promptClosed":
        return patch(this.tabId, (t) => ({ prompts: t.prompts.filter((p) => p.id !== e.id) }));
      case "banner":
        this.said(e.text);
        return patch(this.tabId, { banner: e.text });
      case "notice":
        return toast(e.message);
      case "transfer":
        copied(this.tabId, e.transfer);
        return set((s) => {
          // Saving the same file again replaces the line about the last time.
          const old = (s.transfers[this.tabId] ?? []).filter((t) => t.id === e.transfer.id || t.name !== e.transfer.name || t.state !== "done" || !t.upload);
          const list = old.some((t) => t.id === e.transfer.id) ? old.map((t) => (t.id === e.transfer.id ? e.transfer : t)) : [...old, e.transfer];
          return { transfers: { ...s.transfers, [this.tabId]: list } };
        });
      case "stats":
        return set((s) => ({ stats: { ...s.stats, [this.tabId]: [...(s.stats[this.tabId] ?? []).slice(-59), e.stats] } }));
      case "connected":
        this.settle();
        patch(this.tabId, { state: "connected", info: e.info, opened: true, since: Date.now(), prompts: [], again: null });
        return this.connected(id);
      case "closed":
        this.settle();
        this.ended();
        return patch(this.tabId, { state: "ended", exitStatus: e.exitStatus, byUser: e.byUser, prompts: [], again: null });
      case "failed": {
        this.settle();
        if (e.wasConnected) this.lost();
        this.ended();
        const tab = find(this.tabId);
        const tries = tab?.again?.tries ?? 0;
        const wait = tab && (e.wasConnected || tab.again) && get().snap?.settings.autoReconnect ? waitAfter(e.error, tries) : null;
        patch(this.tabId, (t) => ({
          state: "ended", error: e.error, opened: e.wasConnected || t.opened, prompts: [],
          again: wait === null ? null : { tries: tries + 1, at: Date.now() + wait * 1000 },
        }));
        if (wait !== null) this.timer = window.setTimeout(() => void this.connect({}, true), wait * 1000);
      }
    }
  }

  /** Stops waiting for the next try, or makes it now. */
  retry(now: boolean) {
    clearTimeout(this.timer);
    if (now) void this.connect({}, true);
    else patch(this.tabId, { again: null });
  }

  disconnect() {
    clearTimeout(this.timer);
    if (this.live && !this.signedIn && find(this.tabId)?.state === "connecting" && find(this.tabId)?.hostId) {
      // Still waiting for its turn, so the engine does not know about it yet.
      this.live = null;
      return patch(this.tabId, { state: "ended", byUser: true, error: { code: "cancelled", message: "Cancelled." }, again: null });
    }
    if (this.live) void ipc.call("close_session", { id: this.live }).catch(() => {});
    patch(this.tabId, { again: null });
  }

  dispose() {
    this.disconnect();
    this.settle();
    this.live = null;
  }
}

/** How soon a server asks again when it did not like a password. */
const REFUSAL = 6000;

/** A pane with a terminal in it. */
export class Session extends Link {
  readonly term: Terminal;
  readonly search = new SearchAddon();
  private fitter = new FitAddon();
  private webgl: WebglAddon | null = null;
  private el: HTMLElement | null = null;
  private writer: Writer | null = null;
  private meter: Meter | null = null;
  /** A program ran here, and may have left the terminal in an odd mode. */
  private used = false;
  /** The line of a password prompt that has been answered, or that the user is typing at. */
  private answered: number | null = null;
  /** Runs while a password that was just entered may yet be refused. */
  private entered = 0;
  private doing: Doing;
  private quiet = 0;
  private offering = 0;

  constructor(tabId: string) {
    super(tabId);
    const s = get().snap!.settings.terminal;
    this.term = new Terminal({
      allowProposedApi: true,
      fontFamily: fontStack(s),
      fontSize: s.fontSize,
      lineHeight: s.lineHeight,
      cursorStyle: s.cursorStyle,
      cursorBlink: s.cursorBlink,
      cursorInactiveStyle: "outline",
      scrollback: s.scrollback,
      macOptionIsMeta: s.optionAsMeta,
      theme: colours(s, tabId),
      minimumContrastRatio: 3,
      linkHandler: { activate: (e, url) => this.openLink(e, url) },
    });
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(this.search);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.loadAddon(new WebLinksAddon((e, url) => this.openLink(e, url)));
    this.doing = new Doing({ before: () => this.line(0, true), above: (most) => Array.from({ length: most }, (_, i) => this.line(i)) });
    // Programs and shells that say something themselves, in the ways that iTerm and others understand too.
    this.term.parser.registerOscHandler(9, (text) => /^\d+(;|$)/.test(text) || this.says(text));
    this.term.parser.registerOscHandler(777, (text) => text.startsWith("notify;") && this.says(text.slice(7).replace(";", ": ")));
    this.term.parser.registerOscHandler(133, (text) => {
      if (text[0] === "D") this.doing.ended(/^D;\d+/.test(text) ? Number.parseInt(text.slice(2)) : null);
      return true;
    });
    this.term.onData((d) => this.typed(d));
    // Only the oldest mouse protocol uses this. Current programs send plain text reports instead.
    this.term.onBinary((d) => void this.writer?.send(d));
    this.term.onResize(({ cols, rows }) => {
      if (this.live) void ipc.call("resize_session", { id: this.live, cols, rows }).catch(() => {});
    });
    this.term.onWriteParsed(() => this.watch());
    this.term.onRender(() => this.watch()); // Also after scrolling and resizing.
    this.term.onSelectionChange(() => {
      const text = this.term.getSelection();
      if (text && get().snap?.settings.terminal.copyOnSelect) void ipc.call("copy_text", { text }).catch(() => {});
    });
    this.term.attachCustomKeyEventHandler((e) => {
      const act = !isMac && this.clipboardKey(e);
      if (act) {
        if (e.type === "keydown") {
          e.preventDefault();
          act();
        }
        return false;
      }
      if (find(tabId)?.state === "ended") {
        if (e.type === "keydown" && e.key === "Enter" && !e.metaKey && !e.ctrlKey) void this.connect();
        return false;
      }
      if (isMac && e.metaKey && !e.ctrlKey && !e.altKey && e.type === "keydown") {
        const act = { c: this.term.hasSelection() && (() => this.copy()), a: () => this.term.selectAll() }[e.key];
        if (act) {
          e.preventDefault();
          act();
          return false;
        }
      }
      // Leave app shortcuts to the app.
      return !(e.metaKey && isMac) && !commandFor(e);
    });
  }

  /** Copy and paste as Windows Terminal has them. Ctrl+C still interrupts when nothing is selected. */
  private clipboardKey(e: KeyboardEvent): (() => void) | undefined {
    if (!e.ctrlKey || e.altKey || e.metaKey) return;
    const key = e.key.toLowerCase();
    if (e.shiftKey) return { c: () => this.copy(), v: () => void this.paste(), a: () => this.term.selectAll() }[key];
    if (key === "c" && this.term.hasSelection()) {
      return () => {
        this.copy();
        this.term.clearSelection();
      };
    }
  }

  private openLink(e: MouseEvent, url: string) {
    // A plain click should never leave the terminal by surprise.
    if (isMac ? e.metaKey : e.ctrlKey) void attempt(ipc.call("open_url", { text: url }));
    else toast(`Hold ${isMac ? "\u2318" : "Ctrl"} and click to open the link.`);
  }

  /** What the user types goes to every terminal in the tab, if they asked for that. */
  private typed(d: string) {
    const group = get().groups.find((g) => g.id === find(this.tabId)?.group);
    // Each terminal answers for itself when a program asks it something.
    if (!group?.typeInAll || isReport(d)) return this.send(d);
    for (const id of panes(group.layout)) links.get(id) instanceof Session && (links.get(id) as Session).send(d);
  }

  send(d: string) {
    const { asks } = find(this.tabId) ?? {};
    // They are typing it themselves.
    if (asks && !isReport(d)) this.dismiss();
    // A new command, so the password before it was fine. A refusal asks again by itself.
    else if (d.includes("\r")) this.settled(true);
    if (!isReport(d) && this.writer && this.doing.typed(d)) this.began();
    void this.writer?.send(d);
  }

  /** One line of the screen, counted up from the cursor. */
  private line(up: number, toCursor = false) {
    const b = this.term.buffer.active;
    let y = b.baseY + b.cursorY - up;
    let text = b.getLine(y)?.translateToString(!toCursor, 0, toCursor ? b.cursorX : undefined) ?? "";
    // A long line continues on the next row.
    while (y > 0 && b.getLine(y)?.isWrapped) text = (b.getLine(--y)?.translateToString(false) ?? "") + text;
    return text;
  }

  // ---- telling when a command is done ----

  private get after() {
    return (get().snap?.settings.tellAfter ?? 0) * 1000;
  }

  private began() {
    // What is on the screen now is still the prompt from before.
    clearTimeout(this.quiet);
    clearTimeout(this.offering);
    if (this.after) {
      this.offering = window.setTimeout(() => {
        const now = this.doing.current();
        if (now) void offer(brief(now.command));
      }, this.after);
    }
  }

  private heard() {
    if (!this.doing.busy) return;
    this.doing.heard();
    clearTimeout(this.quiet);
    this.quiet = window.setTimeout(() => {
      const done = this.doing.rest();
      if (!done) return;
      if (!this.doing.busy) clearTimeout(this.offering);
      const long = this.after > 0 && done.took >= this.after;
      if (!done.asked && !(long && !looking(this.tabId))) return;
      const bad = done.status !== null && done.status !== 0;
      void tell(`${brief(done.command)} ${bad ? "failed" : "is done"}`, `${this.where()}, after ${duration(done.took)}${bad ? `, with exit status ${done.status}` : ""}.`, `pane ${this.tabId}`);
    }, 300);
  }

  /** At the start of a sentence. */
  private where() {
    const tab = find(this.tabId);
    return tab?.hostId ? `On ${get().snap?.hosts.find((h) => h.id === tab.hostId)?.name ?? "a deleted host"}` : `On this ${COMPUTER}`;
  }

  /** tmux keeps programs running while nothing is connected. */
  private get kept() {
    const tab = find(this.tabId);
    return tab?.pane.kind === "shell" && !!get().snap?.hosts.find((h) => h.id === tab.hostId)?.profiles.find((p) => p.id === tab.profileId)?.advanced.tmux;
  }

  /** What is running here, if the terminal is not waiting for a command. */
  running() {
    const now = this.doing.current();
    return now && { name: brief(now.command), asked: now.asked };
  }

  askWhenDone(on: boolean) {
    this.doing.ask(on);
  }

  private saidAt = 0;
  /** A program asks for a notification. The title says where it comes from, so it cannot pose as something else. */
  private says(text: string) {
    const now = Date.now();
    if (!text.trim() || !this.after || looking(this.tabId) || now - this.saidAt < 5000) return true;
    this.saidAt = now;
    void tell(`${this.where().slice(3).replace(/^this/, "This")} says`, text.slice(0, 300), `pane ${this.tabId}`);
    return true;
  }

  protected override lost() {
    const now = this.doing.current();
    if (!now || this.kept || looking(this.tabId)) return;
    const took = Date.now() - now.since;
    if (now.asked || (this.after && took >= this.after)) void tell(`${brief(now.command)} was cut off`, `${this.where()}, after ${duration(took)}. The connection was lost.`, `pane ${this.tabId}`);
  }

  private dismiss() {
    const b = this.term.buffer.active;
    this.answered = b.baseY + b.cursorY;
    patch(this.tabId, { asks: null });
  }

  /** Notices when the cursor waits at a password prompt. The screen is read, so it works in tmux too. */
  private watch() {
    const tab = find(this.tabId);
    const snap = get().snap;
    if (!tab || tab.pane.kind !== "shell" || !snap) return;
    const b = this.term.buffer.active;
    const line = b.baseY + b.cursorY;
    const text = b.getLine(line);
    const profile = snap.hosts.find((h) => h.id === tab.hostId)?.profiles.find((p) => p.id === tab.profileId);
    const waits =
      tab.state === "connected" && snap.settings.offerPasswords && !!text && !!profile &&
      asksPassword(text.translateToString(false, 0, b.cursorX), text.translateToString(false, b.cursorX), profile.username);
    if (!waits || line !== this.answered) this.answered = null;
    let asks: Tab["asks"] = null;
    if (waits && this.answered === null) {
      const refused = this.entered > 0;
      this.settled(false);
      // Out of sight while the user looks back through the scrollback.
      if (b.viewportY === b.baseY) asks = { col: b.cursorX, row: b.cursorY, refused: refused || !!tab.asks?.refused };
    }
    if (JSON.stringify(asks) !== JSON.stringify(tab.asks)) patch(this.tabId, { asks });
  }

  /** The server has accepted or refused the password, so a new one is kept or forgotten. */
  private settled(keep: boolean) {
    if (!this.entered) return;
    clearTimeout(this.entered);
    this.entered = 0;
    if (this.live) void attempt(ipc.call("keep_password", { id: this.live, keep }));
  }

  /** Answers the prompt with the saved password, or with a new one that is then saved. */
  async enterPassword(typed?: string) {
    const id = this.live;
    this.term.focus();
    if (!typed && get().snap?.settings.touchId && !(await attempt(ipc.call("unlock_passwords"))).ok) return;
    // Touch ID or Windows Hello takes a moment. At any other place the password would be typed as a command.
    this.watch();
    if (!id || id !== this.live || !find(this.tabId)?.asks) return toast("The server is no longer asking for a password, so nothing was entered.");
    this.dismiss();
    clearTimeout(this.entered);
    this.entered = window.setTimeout(() => this.settled(true), REFUSAL);
    const r = await attempt(ipc.call("enter_password", { id, typed: typed ?? null }));
    this.term.focus();
    if (r.ok) return;
    this.settled(false);
    this.answered = null;
    this.watch();
  }

  protected override size() {
    return { cols: this.term.cols, rows: this.term.rows };
  }

  protected override starting(id: string) {
    this.writer = null;
    if (!this.kept) this.doing.clear();
    this.meter = new Meter(id);
    if (!this.used) return;
    this.used = false;
    // Leave full-screen programs, mouse reporting and odd modes behind, but keep the scrollback.
    // The first code also moves the cursor back, so it is only right if one was really open.
    const full = this.term.buffer.active.type === "alternate" ? "\x1b[?1049l" : "";
    this.term.write(`${full}\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[!p\x1b[0m\r\n`);
  }

  protected override data(b: Uint8Array) {
    const { meter } = this;
    this.term.write(b, () => {
      meter?.drawn(b.length);
      this.heard();
    });
    const tab = find(this.tabId);
    if (tab && get().view === "hosts") dispatchEvent(new CustomEvent("patchbay:traffic", { detail: tab.hostId }));
    if (tab && !tab.unread && (get().view !== "sessions" || tab.group !== activeGroup()?.id)) patch(this.tabId, { unread: true });
  }

  protected override said(text: string) {
    // Shown while signing in, then kept at the top of the scrollback as ssh does.
    this.term.write(`\x1b[2m${text.replace(/\n/g, "\r\n")}\x1b[0m\r\n`);
  }

  protected override connected(id: string) {
    this.writer = new Writer(id);
    this.used = true;
    if (get().activeTab === this.tabId && get().view === "sessions" && !document.querySelector("dialog[open]")) this.term.focus();
  }

  protected override ended() {
    this.writer = null;
    clearTimeout(this.entered);
    this.entered = 0;
    this.answered = null;
    patch(this.tabId, { asks: null });
  }

  mount(el: HTMLElement) {
    if (this.el === el) return;
    this.el = el;
    if (this.term.element) el.appendChild(this.term.element);
    else this.term.open(el);
    this.fit();
    this.wake();
  }

  /** Only terminals on screen get a GPU context, because browsers allow just a few. */
  show(visible: boolean) {
    if (visible && !this.webgl) {
      try {
        const gl = new WebglAddon();
        gl.onContextLoss(() => {
          gl.dispose();
          this.webgl = null;
        });
        this.term.loadAddon(gl);
        this.webgl = gl;
      } catch {
        this.webgl = null; // The slower built-in renderer takes over.
      }
    } else if (!visible && this.webgl) {
      this.webgl.dispose();
      this.webgl = null;
    }
    if (visible) this.fit();
  }

  fit() {
    if (this.el?.offsetWidth && this.el.offsetHeight) this.fitter.fit();
  }

  apply(s: TerminalSettings) {
    Object.assign(this.term.options, {
      fontFamily: fontStack(s),
      fontSize: s.fontSize,
      lineHeight: s.lineHeight,
      cursorStyle: s.cursorStyle,
      cursorBlink: s.cursorBlink,
      scrollback: s.scrollback,
      macOptionIsMeta: s.optionAsMeta,
      theme: colours(s, this.tabId),
    });
    this.fit();
  }

  override dispose() {
    super.dispose();
    clearTimeout(this.entered);
    clearTimeout(this.quiet);
    clearTimeout(this.offering);
    this.webgl?.dispose();
    this.term.dispose();
  }

  async paste() {
    const r = await attempt(ipc.call<string>("read_clipboard"));
    if (r.ok && r.value) this.term.paste(r.value);
    this.term.focus();
  }

  /** Puts text on the command line as if pasted, for the user to look at and send. */
  insert(text: string) {
    this.term.paste(text);
    this.term.focus();
  }

  copy() {
    const text = this.term.getSelection();
    if (text) void attempt(ipc.call("copy_text", { text }));
    this.term.focus();
  }
}

const links = new Map<string, Link>();

/** Whether the user has this pane in front of them. */
function looking(id: string) {
  const tab = find(id);
  if (!tab || !document.hasFocus()) return false;
  return sideOf(tab) ? get().view === "files" : get().view === "sessions" && tab.group === activeGroup()?.id;
}

const begun = new Map<string, number>();
/** Says when a copy that took long has arrived, or has not. */
function copied(tabId: string, t: Transfer) {
  const after = (get().snap?.settings.tellAfter ?? 0) * 1000;
  if (t.state === "running" || t.state === "counting") return void begun.set(t.id, begun.get(t.id) ?? Date.now());
  const took = Date.now() - (begun.get(t.id) ?? Date.now());
  begun.delete(t.id);
  if (!after || took < after || t.state === "cancelled" || looking(tabId)) return;
  const place = t.to || `this ${COMPUTER}`;
  void tell(t.state === "done" ? `${t.name} is copied` : `${t.name} was not copied`, t.state === "done" ? `To ${place}, after ${duration(took)}.` : (t.note ?? "Something went wrong."), `pane ${tabId}`);
}

export function link(tabId: string): Link {
  let l = links.get(tabId);
  if (!l) {
    const tab = find(tabId);
    links.set(tabId, (l = tab && !isTerminal(tab) ? new Link(tabId) : new Session(tabId)));
  }
  return l;
}

/** The last lines on the screen of the first terminal that is open on a host. */
export function tailOf(hostId: string, lines = 7): string {
  const tab = get().tabs.find((t) => t.hostId === hostId && t.state === "connected" && isTerminal(t));
  const l = tab && links.get(tab.id);
  if (!(l instanceof Session)) return "";
  const b = l.term.buffer.active;
  const out: string[] = [];
  for (let y = b.baseY + l.term.rows - 1; y >= 0 && out.length < lines; y--) {
    const text = b.getLine(y)?.translateToString(true) ?? "";
    if (text || out.length) out.unshift(text);
  }
  return out.join("\n").replace(/^\n+/, "");
}

/** The terminal of a pane that has one. */
export const session = (tabId: string) => link(tabId) as Session;

export const eachSession = (f: (s: Session) => void) => links.forEach((l) => l instanceof Session && f(l));

// The network is back, or the lid is open again: no need to wait out the clock.
addEventListener("online", () => {
  for (const t of get().tabs) if (t.again?.at) links.get(t.id)?.retry(true);
});

// ---- panes and tabs --------------------------------------------------------------------------

export const activeGroup = (): Group | undefined => {
  const { groups, activeTab } = get();
  const group = activeTab && find(activeTab)?.group;
  return groups.find((g) => g.id === group);
};

export interface NewPane {
  pane: PaneKind;
  hostId?: string;
  profileId?: string;
  keyId?: string;
  path?: string;
}

/** Terminals on one host each keep their own tmux session, and get the same one back. */
function freeSlot(hostId: string) {
  const used = new Set(get().tabs.filter((t) => t.hostId === hostId && t.pane.kind === "shell").map((t) => t.slot));
  let n = 1;
  while (used.has(n)) n++;
  return n;
}

const newTab = (p: NewPane, group: string): Tab => ({
  id: uid(), group, pane: p.pane, hostId: p.hostId ?? "", profileId: p.profileId ?? "", keyId: p.keyId, slot: p.pane.kind === "shell" ? freeSlot(p.hostId ?? "") : 0,
  state: "connecting", stage: null, prompts: [], banner: null, info: null, error: null, opened: false, exitStatus: null, byUser: false, since: Date.now(), unread: false,
  resting: false, again: null, asks: null, path: p.path,
});

/** Opens a pane in a tab of its own, or next to another one. */
export function openPane(p: NewPane, next?: { to: string; dir: "row" | "column"; at?: number }): string {
  const beside = next && find(next.to);
  const tab = newTab(p, beside ? beside.group : uid());
  set((s) => ({
    tabs: [...s.tabs, tab],
    groups: beside
      ? s.groups.map((g) => (g.id === beside.group ? { ...g, layout: split(g.layout, beside.id, tab.id, next.dir, next.at), front: tab.id } : g))
      : [...s.groups, { id: tab.group, layout: tab.id, typeInAll: false, front: tab.id }],
    activeTab: tab.id, view: "sessions", palette: false,
  }));
  return tab.id;
}

const MOST_PANES = 8;

export const profileOf = (t: Tab) => get().snap?.hosts.find((h) => h.id === t.hostId)?.profiles.find((p) => p.id === t.profileId);
/** The long pause that a router or a boot loader listens for. */
export const sendBreak = (t: Tab) => attempt(ipc.call("send_break", { id: link(t.id).live }));

/** Another of the same beside the current pane. It shares the connection, so nothing is asked again. */
export function splitPane(dir: "row" | "column") {
  const tab = find(get().activeTab ?? "");
  const group = activeGroup();
  if (!tab || !group || get().view !== "sessions") return;
  if (tab.pane.kind === "shell" && profileOf(tab)?.protocol === "serial") return toast("A serial port can only be open once.");
  if (panes(group.layout).length >= MOST_PANES) return toast("This tab is full. Open another one instead.");
  const pane: PaneKind = tab.pane.kind === "server" ? { kind: "shell" } : tab.pane;
  openPane({ ...tab, pane }, { to: tab.id, dir });
}

// ---- the two sides of the Files page -------------------------------------------------------------

export const sideOf = (t: Tab): SideName | null => (t.group === "left" || t.group === "right" ? t.group : null);
export const onSide = (side: SideName, tabs = get().tabs) => tabs.find((t) => t.group === side);
export const isCopying = (id: string) => !!get().transfers[id]?.some((t) => t.state === "running" || t.state === "counting");

/** Shows a place on one side, or nothing. What was there is disconnected. */
export function setSide(side: SideName, p: Omit<NewPane, "pane"> & { as?: { user: string; via: "su" | "sudo" } } | null) {
  const old = onSide(side);
  if (old) closeTab(old.id);
  if (p) set((s) => ({ tabs: [...s.tabs, newTab({ ...p, pane: { kind: "files", as: p.as } }, side)] }));
}

/** The files of a host, with this computer beside them. */
export function openFiles(hostId: string, o: { profileId?: string; path?: string } = {}) {
  const host = get().snap?.hosts.find((h) => h.id === hostId);
  if (!host) return;
  const profileId = o.profileId ?? host.defaultProfileId;
  if (!hasFiles(host.profiles.find((p) => p.id === profileId))) return toast("Files need SSH or FTP. This connection has neither.");
  const [left, right] = [onSide("left"), onSide("right")];
  const there = [left, right].find((t) => t && t.hostId === hostId && t.profileId === profileId && t.pane.kind === "files" && !t.pane.as && !o.path);
  set({ view: "files", palette: false });
  if (there) return;
  // Changing a side would cut off what is being copied.
  if (right && [left, right].some((t) => t && isCopying(t.id))) return toast("Files are still being copied. When that is done, you can open another host here.");
  if (!left) setSide("left", {});
  const side = left?.hostId && right && !right.hostId ? "left" : "right";
  setSide(side, { hostId, profileId, path: o.path });
}

/** The same list of files, seen as another user of the server, or as oneself again. */
export function seeAs(id: string, as: { user: string; via: "su" | "sudo" } | null) {
  const t = find(id);
  if (!t) return;
  const pane: NewPane = { pane: { kind: "files", as: as ?? undefined }, hostId: t.hostId, profileId: t.profileId, keyId: t.keyId };
  const side = sideOf(t);
  if (side) return setSide(side, { ...pane, as: as ?? undefined });
  openPane(pane, { to: id, dir: "row" });
  closeTab(id);
}

/** Shows files or status beside the current terminal, or puts them away again. */
export function togglePane(kind: "files" | "server") {
  const tab = find(get().activeTab ?? "");
  if (!tab || get().view !== "sessions") return;
  if (!tab.hostId) return toast("This terminal is on your own computer. Open one on a host first.");
  const p = profileOf(tab);
  if (p && !isSsh(p)) return toast(`Files and status need SSH. This connection uses ${p.protocol === "serial" ? "a serial port" : "Telnet"}.`);
  const there = get().tabs.find((t) => t.group === tab.group && t.hostId === tab.hostId && t.pane.kind === kind);
  if (there) return closeTab(there.id);
  openPane({ ...tab, pane: { kind } }, { to: tab.id, dir: "row", at: 0.6 });
}

export function resizePanes(group: string, path: string, at: number) {
  set((s) => ({ groups: s.groups.map((g) => (g.id === group ? { ...g, layout: resize(g.layout, path, at) } : g)) }));
}

export function typeInAll(on?: boolean) {
  const g = activeGroup();
  if (g) set((s) => ({ groups: s.groups.map((x) => (x.id === g.id ? { ...x, typeInAll: on ?? !x.typeInAll } : x)) }));
}

export interface ConnectOptions {
  profileId?: string;
  keyId?: string;
  /** "builtin" or the id of another terminal app. Defaults to the setting. */
  app?: string;
  /** Open another one even if this host is already connected. */
  another?: boolean;
}

/** What happens when someone clicks a host. */
export async function connectHost(hostId: string, o: ConnectOptions = {}) {
  const { snap, tabs } = get();
  const host = snap?.hosts.find((h) => h.id === hostId);
  if (!snap || !host) return;
  const profileId = o.profileId ?? host.defaultProfileId;
  const profile = host.profiles.find((p) => p.id === profileId);
  // There is nothing to type into, only files.
  if (isFtp(profile)) return openFiles(hostId, { profileId });
  const app = o.app ?? snap.settings.openIn;
  // Other terminals are handed an ssh command.
  if (app !== "builtin" && isSsh(profile)) {
    try {
      const name = await ipc.call<string>("open_external", { app, hostId, profileId, keyId: o.keyId });
      toast(`Opened ${host.name} in ${name}.`);
    } catch (e) {
      toastError(e);
    }
    return;
  }
  const same = tabs.filter((t) => t.pane.kind === "shell" && t.hostId === hostId && t.profileId === profileId);
  const open = same.find((t) => (t.state !== "ended" || t.resting || t.again) && !o.keyId);
  // A serial port cannot be opened twice.
  if (open && (!o.another || profile?.protocol === "serial")) return showTab(open.id);
  // An ended tab for the same host has served its purpose.
  const stale = same.find((t) => t.state === "ended" && !t.opened && !t.resting);
  if (stale) closeTab(stale.id);
  openPane({ pane: { kind: "shell" }, hostId, profileId, keyId: o.keyId });
}

/** The status of a host in a tab of its own, or in the one that is already open. */
export function openStatus(hostId: string) {
  const host = get().snap?.hosts.find((h) => h.id === hostId);
  if (!host) return;
  const there = get().tabs.find((t) => t.pane.kind === "server" && t.hostId === hostId && t.state !== "ended");
  if (there) return showTab(there.id);
  openPane({ pane: { kind: "server" }, hostId, profileId: host.defaultProfileId });
}

/** Connects to the server, runs the database's own client there and signs in. */
export function openDatabase(id: string, o: { another?: boolean } = {}) {
  const { snap, tabs } = get();
  const d = snap?.databases.find((x) => x.id === id);
  const host = snap?.hosts.find((h) => h.id === d?.hostId);
  if (!d || !host) return;
  const same = tabs.filter((t) => t.pane.kind === "database" && t.pane.id === id);
  const open = same.find((t) => t.state !== "ended" || t.again);
  if (open && !o.another) return showTab(open.id);
  // One that has ended is in the way, unless there is something to read in it.
  same.filter((t) => t.state === "ended" && (!t.opened || t.error)).forEach((t) => closeTab(t.id));
  openPane({ pane: { kind: "database", id, name: d.name }, hostId: host.id, profileId: host.defaultProfileId });
}

/** Where a notification leads to. */
export function openAbout(about: string) {
  const [kind, id] = about.split(" ");
  if (kind === "run") return choose("commands", id);
  if (kind === "server") return openStatus(id);
  const tab = find(id);
  if (!tab) return;
  if (sideOf(tab)) return set({ view: "files", palette: false });
  showTab(id);
}

export const openLocal = () => openPane({ pane: { kind: "local" } });

export function showTab(id: string) {
  const group = find(id)?.group;
  set((s) => ({
    activeTab: id, view: "sessions", palette: false,
    groups: s.groups.map((g) => (g.id === group ? { ...g, front: id } : g)),
    tabs: s.tabs.map((t) => (t.group === group && t.unread ? { ...t, unread: false } : t)),
  }));
  const focus = () => {
    const t = find(id);
    if (t && get().activeTab === id && t.state !== "connecting" && isTerminal(t) && !document.querySelector("dialog[open]")) (links.get(id) as Session | undefined)?.term.focus();
  };
  // At once for a pane that is on screen, so the next letter does not land in the old one.
  focus();
  requestAnimationFrame(focus);
}

/** Notes which pane the user is in, without moving the keyboard. */
export function focusPane(id: string) {
  const tab = find(id);
  if (tab && get().activeTab !== id) set((s) => ({ activeTab: id, groups: s.groups.map((g) => (g.id === tab.group ? { ...g, front: id } : g)) }));
}

export function closeTab(id: string) {
  links.get(id)?.dispose();
  links.delete(id);
  set((s) => {
    const gone = s.tabs.find((t) => t.id === id);
    const at = s.groups.findIndex((g) => g.id === gone?.group);
    if (!gone) return s;
    const tabs = s.tabs.filter((t) => t.id !== id);
    const drop = <T>(r: Record<string, T>) => Object.fromEntries(Object.entries(r).filter(([k]) => k !== id));
    // A side of the Files page is not in any tab.
    if (at < 0) return { tabs, transfers: drop(s.transfers), stats: drop(s.stats) };
    const order = panes(s.groups[at].layout);
    const layout = without(s.groups[at].layout, id);
    const i = order.indexOf(id);
    const next = order[i + 1] ?? order[i - 1];
    const groups: Group[] = layout ? s.groups.map((g, n) => (n === at ? { ...g, layout, front: g.front === id ? next : g.front, typeInAll: g.typeInAll && order.length > 2 } : g)) : s.groups.filter((_, n) => n !== at);
    return {
      tabs, groups, transfers: drop(s.transfers), stats: drop(s.stats),
      activeTab: s.activeTab !== id ? s.activeTab : layout ? next : (groups[Math.min(at, groups.length - 1)]?.front ?? null),
    };
  });
  const { activeTab, view } = get();
  if (view !== "sessions") return;
  if (activeTab) showTab(activeTab);
  else set({ view: "hosts" });
}

export function stepTab(by: number) {
  const { groups } = get();
  if (!groups.length) return;
  const i = groups.findIndex((g) => g.id === activeGroup()?.id);
  showTab(groups[(i + by + groups.length) % groups.length].front);
}

export function stepPane(by: number) {
  const g = activeGroup();
  if (!g) return;
  const order = panes(g.layout);
  showTab(order[(order.indexOf(get().activeTab!) + by + order.length) % order.length]);
}

// ---- the tabs from last time -----------------------------------------------------------------

/** Remembers which hosts are open, and brings them back without connecting to all of them at once. */
export function keepTabs() {
  const { snap } = get();
  if (snap?.settings.restoreTabs && snap.openTabs.length) {
    const tabs: Tab[] = [];
    for (const o of snap.openTabs) {
      if (!snap.hosts.some((h) => h.id === o.hostId && h.profiles.some((p) => p.id === o.profileId))) continue;
      const t = newTab({ pane: { kind: "shell" }, ...o }, uid());
      tabs.push({ ...t, slot: tabs.filter((x) => x.hostId === o.hostId).length + 1, state: "ended", resting: true });
    }
    if (tabs.length) set({ tabs, groups: tabs.map((t) => ({ id: t.group, layout: t.id as Layout, typeInAll: false, front: t.id })), activeTab: tabs[0].id, view: "sessions" });
  }
  let saved = "";
  let timer = 0;
  useTabs(() => {
    if (!get().snap?.settings.restoreTabs) return;
    const list = get().tabs.filter((t) => t.pane.kind === "shell" && !t.keyId).map(({ hostId, profileId }) => ({ hostId, profileId }));
    const now = JSON.stringify(list);
    if (now === saved) return;
    saved = now;
    clearTimeout(timer);
    timer = window.setTimeout(() => void ipc.call("save_open_tabs", { tabs: list }).catch(() => {}), 400);
  });
}

const useTabs = (f: () => void) => {
  f();
  useStore.subscribe(f);
};

// Lets the end-to-end tests read the screen, which is drawn on a canvas. Not in real builds.
if (import.meta.env.MODE !== "production") {
  Object.assign(window, {
    terminalRows: () => session(get().activeTab!).term.rows,
    terminalText: (n?: number) => {
      const g = activeGroup();
      const id = n === undefined ? get().activeTab : g && panes(g.layout)[n];
      const l = links.get(id ?? "");
      if (!(l instanceof Session)) return "";
      const b = l.term.buffer.active;
      return Array.from({ length: b.length }, (_, i) => b.getLine(i)?.translateToString(true) ?? "").join("\n");
    },
  });
}
