import { create } from "zustand";
import { asError, ipc } from "./ipc";
import type { AppError, ConfigStatus, ConnectionInfo, Host, ImportCandidate, Probe, Question, Settings, Snapshot, Stage } from "./types";

export type View = "overview" | "hosts" | "keys" | "sessions" | "settings";

export interface Tab {
  id: string;
  hostId: string;
  profileId: string;
  /** Set when this connection uses a different key from the profile's own. */
  keyId?: string;
  state: "connecting" | "connected" | "ended";
  stage: { stage: Stage; hop: number; hops: number; label: string } | null;
  prompts: { id: string; question: Question }[];
  banner: string | null;
  info: ConnectionInfo | null;
  error: AppError | null;
  /** The shell was open at some point in this attempt. */
  opened: boolean;
  exitStatus: number | null;
  byUser: boolean;
  since: number;
  /** Output arrived while another tab was showing. */
  unread: boolean;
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
}

interface State {
  snap: Snapshot | null;
  fatal: AppError | null;
  view: View;
  tabs: Tab[];
  activeTab: string | null;
  sheet: SheetState | null;
  palette: boolean;
  sidebar: boolean;
  /** The theme in use, after "match system" is worked out. */
  look: "light" | "dark";
  selectedKey: string | null;
  keyDialog: "generate" | null;
  importing: ImportCandidate | null;
  /** The host someone wants to reach with a different key, just this once. */
  pickKeyFor: string | null;
  toasts: Toast[];
  probes: Record<string, Probe | "checking">;
  config: ConfigStatus | null;
  welcome: { keys: number; hosts: number } | null;
}

export const useStore = create<State>(() => ({
  snap: null,
  fatal: null,
  view: "overview",
  tabs: [],
  activeTab: null,
  sheet: null,
  palette: false,
  sidebar: true,
  look: "light",
  selectedKey: null,
  keyDialog: null,
  importing: null,
  pickKeyFor: null,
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
  setTimeout(() => dismissToast(t.id), t.tone === "error" || t.action ? 9000 : 4000);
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
/** Fetches the latest state. Calls made while one is running share a single follow-up. */
export function refresh(): Promise<void> {
  if (refreshing) {
    again = true;
    return refreshing;
  }
  refreshing = (async () => {
    do {
      again = false;
      const [snap, config] = await Promise.all([ipc.call<Snapshot>("snapshot"), ipc.call<ConfigStatus>("config_status")]);
      set({ snap, config });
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
  void attempt(ipc.call("save_settings", settings));
}

export function go(view: View) {
  set({ view, palette: false });
}

/** Which hosts have an open connection, for status everywhere in the app. */
export function liveHosts(tabs: Tab[]): Record<string, "connected" | "connecting"> {
  const out: Record<string, "connected" | "connecting"> = {};
  for (const t of tabs) {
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
