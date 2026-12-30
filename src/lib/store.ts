import { create } from "zustand";
import { asError, ipc } from "./ipc";
import type { Layout } from "./layout";
import type { Watch } from "./watch";
import type { AppError, ConfigStatus, ConnectionInfo, ForwardStatus, Host, ImportCandidate, Probe, Question, Release, Settings, Snapshot, Stage, Stats, Transfer, Via, Workspace } from "./types";

export type View = "hosts" | "files" | "keys" | "access" | "sessions" | "ports" | "commands" | "settings";

/** What a pane shows. All but files and server are terminals. */
export type PaneKind = { kind: "shell" } | { kind: "local" } | { kind: "container"; id: string; name: string; logs: boolean } | { kind: "database"; id: string; name: string } | { kind: "files"; as?: { user: string; via: Via } } | { kind: "server" };

/** What to do about names that are already taken. */
export type OnConflict = "ask" | "replace" | "keepBoth" | "skip";

/** The two sides of the Files page. Each is a pane whose `group` is its side. */
export type SideName = "left" | "right";

/** One pane, and its connection. Panes that share a tab have the same `group`. */
export interface Tab {
  id: string;
  group: string;
  pane: PaneKind;
  /** Empty for this computer. */
  hostId: string;
  profileId: string;
  /** Set when this connection uses a different key from the profile's own. */
  keyId?: string;
  /** The tmux session this terminal keeps on the server. */
  slot: number;
  state: "connecting" | "connected" | "ended";
  stage: { stage: Stage; hop: number; hops: number; label: string } | null;
  prompts: { id: string; question: Question }[];
  banner: string | null;
  info: ConnectionInfo | null;
  error: AppError | null;
  /** It was open at some point, so what it shows is worth keeping. */
  opened: boolean;
  exitStatus: number | null;
  byUser: boolean;
  since: number;
  /** Output arrived while another tab was showing. */
  unread: boolean;
  /** Brought back from last time, and not connected until someone looks at it. */
  resting: boolean;
  /** Reconnecting by itself: how many tries so far, and when the next one is. Zero means now. */
  again: { tries: number; at: number } | null;
  /** The folder a list of files shows, or is to begin with. */
  path?: string;
  /** The cell where a program waits for the account's password, while Patchbay offers to enter it. */
  asks: { col: number; row: number; refused: boolean } | null;
}

export interface Group {
  id: string;
  layout: Layout;
  /** Typing goes to every terminal in the group. */
  typeInAll: boolean;
  /** The pane to go back to. */
  front: string;
}

/** Work on a server that has no pane: a port, one command, or putting a key there. */
export interface Task {
  id: string;
  hostId: string;
  state: "connecting" | "on" | "ended";
  stage: Tab["stage"];
  prompts: Tab["prompts"];
  error: AppError | null;
  output: string;
  exitStatus: number | null;
  byUser: boolean;
  status: ForwardStatus | null;
  installed: { added: boolean; removed: number } | null;
  again: Tab["again"];
}

/** A command that was run on one or more hosts. */
export interface Run {
  id: string;
  name: string;
  command: string;
  at: number;
  hostIds: string[];
}

export interface Toast {
  id: number;
  tone: "plain" | "error";
  message: string;
  hint?: string;
  action?: { label: string; run: () => void };
}

export interface SheetState {
  /** Null when adding. */
  host: Host | null;
  /** Start on this profile. */
  profileId?: string;
  /** Show the part with the passwords. */
  passwords?: boolean;
}

interface State {
  snap: Snapshot | null;
  fatal: AppError | null;
  view: View;
  tabs: Tab[];
  groups: Group[];
  /** The pane that has the user's attention. */
  activeTab: string | null;
  transfers: Record<string, Transfer[]>;
  /** The latest readings from each server pane, oldest first. */
  stats: Record<string, Stats[]>;
  /** By purpose: `port:<id>`, `run:<run>:<host>` or `key:<host>`. */
  tasks: Record<string, Task>;
  runs: Run[];
  /** What the user wants to be told about, by host. */
  watches: Record<string, Watch>;
  /** Files being dragged: from one list to another, or from the Finder, which has no `from`. */
  carrying: { from: string | null; names: string[]; x: number; y: number } | null;
  /** The list they would land in, and the folder in it if they are over one. */
  over: { tabId: string; folder: string | null } | null;
  /** Some of what is being copied is already there. `go` carries on with the answer. */
  clash: { names: string[]; folder: string; go: (how: OnConflict) => void } | null;
  /** The list whose files someone wants to see as another user. */
  switching: string | null;
  sheet: SheetState | null;
  palette: boolean;
  /** The theme in use, after "match system" is worked out. */
  look: "light" | "dark";
  /** A newer version that is out, once it is known. */
  newer: Release | null;
  /** The name that is chosen on each page. */
  chosen: Partial<Record<View, string>>;
  keyDialog: "generate" | null;
  /** A workspace being named: an existing one, or a new one for a host. */
  naming: { w?: Workspace; hostId?: string } | null;
  importing: ImportCandidate | null;
  /** The host someone wants to reach with a different key, just this once. */
  pickKeyFor: string | null;
  /** Putting a key on a server. */
  installing: { hostId: string; profileId: string; keyId: string } | null;
  /** The key someone is replacing everywhere. */
  replacing: string | null;
  /** A port being added or changed. */
  portSheet: { id?: string; hostId?: string } | null;
  /** A database being added or changed. */
  databaseSheet: { id?: string; hostId?: string } | null;
  commandSheet: { id?: string; command?: string } | null;
  /** Choosing where to run a command. */
  runSheet: { name: string; command: string; hostIds?: string[] } | null;
  toasts: Toast[];
  probes: Record<string, Probe | "checking">;
  config: ConfigStatus | null;
  welcome: { keys: number; hosts: number } | null;
}

export const useStore = create<State>(() => ({
  snap: null,
  fatal: null,
  view: "hosts",
  tabs: [],
  groups: [],
  activeTab: null,
  transfers: {},
  stats: {},
  tasks: {},
  runs: [],
  watches: {},
  carrying: null,
  over: null,
  clash: null,
  switching: null,
  sheet: null,
  palette: false,
  look: "light",
  newer: null,
  chosen: {},
  keyDialog: null,
  naming: null,
  importing: null,
  pickKeyFor: null,
  installing: null,
  replacing: null,
  portSheet: null,
  databaseSheet: null,
  commandSheet: null,
  runSheet: null,
  toasts: [],
  probes: {},
  config: null,
  welcome: null,
}));

export const set = useStore.setState;
export const get = useStore.getState;

let nextToast = 1;
export function toast(message: string, extra: Partial<Omit<Toast, "id" | "message">> = {}) {
  const t: Toast = { id: nextToast++, tone: "plain", message, ...extra };
  set((s) => ({ toasts: [...s.toasts.slice(-2), t] }));
  const leave = () => setTimeout(() => dismissToast(t.id), t.tone === "error" || t.action ? 9000 : 4000);
  // Nobody reads it while they are in another app, so it waits for them.
  if (document.hasFocus()) leave();
  else addEventListener("focus", leave, { once: true });
}

export const dismissToast = (id: number) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));

export function toastError(e: unknown) {
  const { code, message, hint } = asError(e);
  if (code !== "cancelled") toast(message, { tone: "error", hint });
}

/** Runs a request, shows any error as a toast, and says whether it worked. */
export async function attempt<T>(work: Promise<T>): Promise<{ ok: true; value: T } | { ok: false }> {
  try {
    return { ok: true, value: await work };
  } catch (e) {
    toastError(e);
    return { ok: false };
  }
}

let refreshing: Promise<void> | null = null;
let again = false;
/** Counts changes to the settings, and tells whether some are still on their way to the engine. */
let saves = 0;
let saving = 0;
let saved: Promise<unknown> = Promise.resolve();
/** Fetches the latest state. Calls made while one is running share a single follow-up. */
export function refresh(): Promise<void> {
  if (refreshing) {
    again = true;
    return refreshing;
  }
  refreshing = (async () => {
    do {
      again = false;
      const before = saves;
      const [snap, config] = await Promise.all([ipc.call<Snapshot>("snapshot"), ipc.call<ConfigStatus>("config_status")]);
      // Settings changed in the meantime are newer than this answer. The next one will have them.
      if (saves !== before || saving) again = true;
      const mine = again && get().snap?.settings;
      const { touchId, localTerminal } = snap.settings;
      set({ snap: mine ? { ...snap, settings: { ...mine, touchId, localTerminal } } : snap, config });
      if (again) await saved;
    } while (again);
  })().finally(() => {
    refreshing = null;
  });
  return refreshing;
}

export async function start() {
  try {
    const imported = await ipc.call<number>("first_import");
    await refresh();
    const { snap } = get();
    if (imported > 0) set({ welcome: { hosts: imported, keys: snap?.keys.length ?? 0 } });
    if (snap?.notice) toast(snap.notice, { tone: "error" });
  } catch (e) {
    set({ fatal: asError(e) });
  }
  ipc.on("changed", () => void refresh().catch(() => {}));
  // Keys and config are ordinary files, so look again whenever the user comes back.
  let last = Date.now();
  addEventListener("focus", () => {
    if (Date.now() - last > 2000) {
      last = Date.now();
      void refresh().catch(() => {});
    }
  });
}

export function saveSettings(change: (s: Settings) => Settings) {
  const { snap } = get();
  if (!snap) return;
  const settings = change(snap.settings);
  set({ snap: { ...snap, settings } });
  saves++;
  saving++;
  // One after the other, so the last change is also the one that is kept.
  saved = saved.then(() => attempt(ipc.call("save_settings", settings))).finally(() => saving--);
}

export function go(view: View) {
  set({ view, palette: false });
}

/** Opens a page on one of its names. */
export const choose = (view: View, id: string) => set((s) => ({ view, palette: false, chosen: { ...s.chosen, [view]: id } }));

/** Connections that quitting would end. The files of this computer are not one. */
export const openSessions = (tabs: Tab[]) => tabs.filter((t) => t.state !== "ended" && (t.hostId || t.pane.kind === "local")).length;

/** Which hosts have an open connection, for status everywhere in the app. */
export function liveHosts(tabs: Tab[]): Record<string, "connected" | "connecting"> {
  const out: Record<string, "connected" | "connecting"> = {};
  for (const t of tabs) {
    if (!t.hostId) continue;
    if (t.state === "connected") out[t.hostId] = "connected";
    else if (t.state === "connecting") out[t.hostId] ??= "connecting";
  }
  return out;
}

/** Shortens a path in the home folder to ~, as shells do. */
export function tidy(path: string | null | undefined): string {
  const home = get().snap?.sshDir.replace(/\/\.ssh$/, "");
  return home && path?.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : (path ?? "");
}

export const uid = () => crypto.randomUUID();
