// Terminals live outside React. A tab keeps its terminal, and its scrollback, when the user
// looks at another page and when the connection is made again.

import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import { asError, ipc } from "../lib/ipc";
import { type Tab, attempt, get, set, toast, toastError, uid } from "../lib/store";
import type { SessionEvent, TerminalSettings } from "../lib/types";
import { TERMINAL_THEMES } from "./themes";

export const DEFAULT_FONT = "Commit Mono";
const isMac = navigator.platform.startsWith("Mac");

const patch = (id: string, change: Partial<Tab> | ((t: Tab) => Partial<Tab>)) =>
  set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...(typeof change === "function" ? change(t) : change) } : t)) }));

export function terminalTheme(s: TerminalSettings): "dark" | "light" {
  if (s.theme !== "app") return s.theme;
  return get().look;
}

const fontStack = (s: TerminalSettings) => `${s.fontFamily ? `"${s.fontFamily.replace(/"/g, "")}", ` : ""}"${DEFAULT_FONT}", Menlo, monospace`;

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

/** Reports drawn output back, so the engine can hold a flood at the server. */
class Meter {
  private total = 0;
  private timer = 0;
  constructor(private id: string) {}
  drawn(n: number) {
    this.total += n;
    if (this.total > 128 * 1024) this.flush();
    else this.timer ||= window.setTimeout(() => this.flush(), 60);
  }
  private flush() {
    clearTimeout(this.timer);
    this.timer = 0;
    if (this.total) void ipc.call("drawn", { id: this.id, bytes: this.total }).catch(() => {});
    this.total = 0;
  }
}

export class Session {
  readonly term: Terminal;
  readonly search = new SearchAddon();
  private fitter = new FitAddon();
  private webgl: WebglAddon | null = null;
  private el: HTMLElement | null = null;
  /** The engine's id. New for every connection attempt. */
  private live: string | null = null;
  private writer: Writer | null = null;

  constructor(readonly tabId: string) {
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
      theme: TERMINAL_THEMES[terminalTheme(s)],
      minimumContrastRatio: 3,
      linkHandler: { activate: (e, url) => this.openLink(e, url) },
    });
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(this.search);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.loadAddon(new WebLinksAddon((e, url) => this.openLink(e, url)));
    this.term.onData((d) => void this.writer?.send(d));
    // Only the oldest mouse protocol uses this. Current programs send plain text reports instead.
    this.term.onBinary((d) => void this.writer?.send(d));
    this.term.onResize(({ cols, rows }) => {
      if (this.live) void ipc.call("resize_session", { id: this.live, cols, rows }).catch(() => {});
    });
    this.term.onSelectionChange(() => {
      const text = this.term.getSelection();
      if (text && get().snap?.settings.terminal.copyOnSelect) void ipc.call("copy_text", { text }).catch(() => {});
    });
    this.term.attachCustomKeyEventHandler((e) => {
      const tab = get().tabs.find((t) => t.id === tabId);
      if (tab?.state === "ended") {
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
      return !(e.metaKey && isMac) && !(e.ctrlKey && e.key === "Tab");
    });
  }

  private openLink(e: MouseEvent, url: string) {
    // A plain click should never leave the terminal by surprise.
    if (isMac ? e.metaKey : e.ctrlKey) void attempt(ipc.call("open_url", { text: url }));
    else toast(`Hold ${isMac ? "\u2318" : "Ctrl"} and click to open the link.`);
  }

  mount(el: HTMLElement) {
    if (this.el === el) return;
    this.el = el;
    if (this.term.element) el.appendChild(this.term.element);
    else this.term.open(el);
    this.fit();
    if (!this.live) void this.connect();
  }

  /** Only the terminal on screen gets a GPU context, because browsers allow just a few. */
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
      theme: TERMINAL_THEMES[terminalTheme(s)],
    });
    this.fit();
  }

  async connect(change: { keyId?: string } = {}) {
    const tab = get().tabs.find((t) => t.id === this.tabId);
    if (!tab || (this.live && tab.state !== "ended")) return;
    if (tab.opened) {
      // Leave full-screen programs, mouse reporting and odd modes behind, but keep the scrollback.
      // The first code also moves the cursor back, so it is only right if one was really open.
      const full = this.term.buffer.active.type === "alternate" ? "\x1b[?1049l" : "";
      this.term.write(`${full}\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[!p\x1b[0m\r\n`);
    }
    const id = uid();
    this.live = id;
    this.writer = null;
    const meter = new Meter(id);
    patch(this.tabId, {
      ...change, state: "connecting", stage: null, prompts: [], banner: null, info: null, error: null, opened: false, exitStatus: null, byUser: false, since: Date.now(),
    });
    try {
      await ipc.openSession(
        { sessionId: id, hostId: tab.hostId, profileId: tab.profileId, keyId: change.keyId ?? tab.keyId, cols: this.term.cols, rows: this.term.rows },
        (e) => this.live === id && this.on(e, id),
        (b) => {
          if (this.live !== id) return;
          this.term.write(b, () => meter.drawn(b.length));
          if (get().activeTab !== this.tabId || get().view !== "sessions") {
            if (!get().tabs.find((t) => t.id === this.tabId)?.unread) patch(this.tabId, { unread: true });
          }
        },
      );
    } catch (e) {
      patch(this.tabId, { state: "ended", error: asError(e) });
    }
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
        // Shown while signing in, then kept at the top of the scrollback as ssh does.
        this.term.write(`\x1b[2m${e.text.replace(/\n/g, "\r\n")}\x1b[0m\r\n`);
        return patch(this.tabId, { banner: e.text });
      case "notice":
        return toast(e.message);
      case "connected":
        this.writer = new Writer(id);
        patch(this.tabId, { state: "connected", info: e.info, opened: true, since: Date.now(), prompts: [] });
        if (get().activeTab === this.tabId && get().view === "sessions") this.term.focus();
        return;
      case "closed":
        this.writer = null;
        return patch(this.tabId, { state: "ended", exitStatus: e.exitStatus, byUser: e.byUser, prompts: [] });
      case "failed":
        this.writer = null;
        return patch(this.tabId, { state: "ended", error: e.error, opened: e.wasConnected, prompts: [] });
    }
  }

  disconnect() {
    if (this.live) void ipc.call("close_session", { id: this.live }).catch(() => {});
  }

  dispose() {
    this.disconnect();
    this.live = null;
    this.webgl?.dispose();
    this.term.dispose();
  }

  async paste() {
    const r = await attempt(ipc.call<string>("read_clipboard"));
    if (r.ok && r.value) this.term.paste(r.value);
    this.term.focus();
  }

  copy() {
    const text = this.term.getSelection();
    if (text) void attempt(ipc.call("copy_text", { text }));
    this.term.focus();
  }
}

const sessions = new Map<string, Session>();

export function session(tabId: string): Session {
  let s = sessions.get(tabId);
  if (!s) sessions.set(tabId, (s = new Session(tabId)));
  return s;
}

export const eachSession = (f: (s: Session) => void) => sessions.forEach(f);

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
  const app = o.app ?? snap.settings.openIn;
  if (app !== "builtin") {
    try {
      const name = await ipc.call<string>("open_external", { app, hostId, profileId, keyId: o.keyId });
      toast(`Opened ${host.name} in ${name}.`);
    } catch (e) {
      toastError(e);
    }
    return;
  }
  const open = tabs.find((t) => t.hostId === hostId && t.profileId === profileId && t.state !== "ended" && !o.keyId);
  if (open && !o.another) return showTab(open.id);
  const tab: Tab = {
    id: uid(), hostId, profileId, keyId: o.keyId, state: "connecting", stage: null, prompts: [], banner: null, info: null, error: null,
    opened: false, exitStatus: null, byUser: false, since: Date.now(), unread: false,
  };
  // An ended tab for the same host has served its purpose.
  const stale = tabs.find((t) => t.hostId === hostId && t.profileId === profileId && t.state === "ended" && !t.opened);
  if (stale) closeTab(stale.id);
  set((s) => ({ tabs: [...s.tabs, tab], activeTab: tab.id, view: "sessions", palette: false }));
}

export function showTab(id: string) {
  set((s) => ({ activeTab: id, view: "sessions", palette: false, tabs: s.tabs.map((t) => (t.id === id ? { ...t, unread: false } : t)) }));
  requestAnimationFrame(() => {
    if (get().tabs.find((t) => t.id === id)?.state !== "connecting") sessions.get(id)?.term.focus();
  });
}

export function closeTab(id: string) {
  sessions.get(id)?.dispose();
  sessions.delete(id);
  set((s) => {
    const i = s.tabs.findIndex((t) => t.id === id);
    const tabs = s.tabs.filter((t) => t.id !== id);
    const activeTab = s.activeTab === id ? (tabs[Math.min(i, tabs.length - 1)]?.id ?? null) : s.activeTab;
    return { tabs, activeTab };
  });
}

export function stepTab(by: number) {
  const { tabs, activeTab } = get();
  if (!tabs.length) return;
  const i = tabs.findIndex((t) => t.id === activeTab);
  showTab(tabs[(i + by + tabs.length) % tabs.length].id);
}

// Lets the end-to-end tests read the screen, which is drawn on a canvas. Not in real builds.
if (import.meta.env.MODE !== "production") {
  Object.assign(window, {
    terminalText: () => {
      const b = sessions.get(get().activeTab ?? "")?.term.buffer.active;
      return b ? Array.from({ length: b.length }, (_, i) => b.getLine(i)?.translateToString(true) ?? "").join("\n") : "";
    },
  });
}
