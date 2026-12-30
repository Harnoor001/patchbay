import { Component, type ReactNode, useEffect, useLayoutEffect, useMemo } from "react";
import { HostSheet } from "./components/HostSheet";
import { Icon } from "./components/Icon";
import { ask, Overlays } from "./components/Overlays";
import { Palette } from "./components/Palette";
import { cx } from "./components/ui";
import { plural } from "./lib/format";
import { ipc } from "./lib/ipc";
import { type View, get, go, saveSettings, set, toastError, useStore } from "./lib/store";
import type { AppError, ImportCandidate } from "./lib/types";
import { session, showTab, stepTab } from "./terminal/sessions";
import { Hosts } from "./views/Hosts";
import { Keys, offerImport } from "./views/Keys";
import { Overview } from "./views/Overview";
import { Sessions, requestClose } from "./views/Sessions";
import { Settings } from "./views/Settings";

const VIEWS: { id: View; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "hosts", label: "Hosts" },
  { id: "keys", label: "SSH keys" },
  { id: "sessions", label: "Active sessions" },
];

const zoom = (by: number | null) =>
  saveSettings((s) => ({ ...s, terminal: { ...s.terminal, fontSize: by === null ? 13 : Math.min(32, Math.max(8, s.terminal.fontSize + by)) } }));

const COMMANDS: Record<string, () => void> = {
  "new-host": () => set({ sheet: { host: null } }),
  "new-key": () => set({ view: "keys", keyDialog: "generate" }),
  palette: () => set((s) => ({ palette: !s.palette })),
  settings: () => go("settings"),
  overview: () => go("overview"),
  hosts: () => go("hosts"),
  keys: () => go("keys"),
  sessions: () => go("sessions"),
  sidebar: () => set((s) => ({ sidebar: !s.sidebar })),
  "next-tab": () => stepTab(1),
  "previous-tab": () => stepTab(-1),
  "close-tab": () => {
    const { view, activeTab } = get();
    if (view === "sessions" && activeTab) requestClose(activeTab);
  },
  reconnect: () => {
    const { activeTab, tabs } = get();
    const t = tabs.find((x) => x.id === activeTab);
    if (t?.state === "ended") void session(t.id).connect();
  },
  disconnect: () => {
    const { activeTab } = get();
    if (activeTab) session(activeTab).disconnect();
  },
  find: () => {
    if (get().view === "sessions") dispatchEvent(new Event("patchbay:find"));
  },
  "zoom-in": () => zoom(1),
  "zoom-out": () => zoom(-1),
  "zoom-reset": () => zoom(null),
};

let last = { id: "", at: 0 };
/** Runs a command once, even when both the menu bar and the page saw the same key press. */
function run(id: string) {
  const now = performance.now();
  if (last.id === id && now - last.at < 80) return;
  last = { id, at: now };
  // A dialog that is open has the user's attention. Do not change things behind it.
  if (document.querySelector("dialog.dialog[open], dialog.sheet[open]")) return;
  COMMANDS[id]?.();
}

const KEYS: Record<string, string> = {
  k: "palette", t: "palette", n: "new-host", ",": "settings", w: "close-tab", r: "reconnect", b: "sidebar", f: "find",
  "=": "zoom-in", "+": "zoom-in", "-": "zoom-out", "0": "zoom-reset", "]": "next-tab", "[": "previous-tab", "}": "next-tab", "{": "previous-tab",
};

function shortcut(e: KeyboardEvent) {
  const mac = navigator.platform.startsWith("Mac");
  if (e.ctrlKey && e.key === "Tab") {
    e.preventDefault();
    return run(e.shiftKey ? "previous-tab" : "next-tab");
  }
  // On other systems Ctrl belongs to the shell, so the app uses Ctrl+Shift.
  if (mac ? !e.metaKey || e.ctrlKey : !(e.ctrlKey && e.shiftKey)) return;
  if (/^[1-9]$/.test(e.key)) {
    const t = get().tabs[Number(e.key) - 1];
    if (t) {
      e.preventDefault();
      showTab(t.id);
    }
    return;
  }
  const id = KEYS[e.key.toLowerCase()];
  if (!id || (id === "find" && get().view !== "sessions") || (/[[\]{}]/.test(e.key) && !e.shiftKey)) return;
  e.preventDefault();
  run(id);
}

function useTheme() {
  const theme = useStore((s) => s.snap?.settings.theme ?? "system");
  useLayoutEffect(() => {
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const t = theme === "system" ? (dark.matches ? "dark" : "light") : theme;
      document.documentElement.dataset.theme = t;
      set({ look: t });
    };
    apply();
    dark.addEventListener("change", apply);
    return () => dark.removeEventListener("change", apply);
  }, [theme]);
}

export function App() {
  const snap = useStore((s) => s.snap);
  const fatal = useStore((s) => s.fatal);
  const view = useStore((s) => s.view);
  const sidebar = useStore((s) => s.sidebar);
  const tabs = useStore((s) => s.tabs);
  useTheme();
  const open = useMemo(() => tabs.filter((t) => t.state !== "ended").length, [tabs]);
  const waiting = tabs.some((t) => t.prompts.length > 0);

  useEffect(() => {
    addEventListener("keydown", shortcut);
    // The browser's own menu offers Reload, which would drop every session.
    const quiet = (e: MouseEvent) => !(e.target as HTMLElement).closest("input, textarea") && e.preventDefault();
    addEventListener("contextmenu", quiet);
    ipc.on("menu", ((id: string) => run(id)) as never);
    ipc.on("key-dropped", ((c: ImportCandidate) => offerImport(c)) as never);
    ipc.on("drop-failed", ((e: AppError) => toastError(e)) as never);
    ipc.on("close-requested", (() => {
      const n = get().tabs.filter((t) => t.state !== "ended").length;
      if (!n || !get().snap?.settings.confirmClose) return void ipc.quit();
      ask({
        title: `Quit with ${plural(n, "open session")}?`,
        body: <p>Programs running in {n === 1 ? "it" : "them"} will stop, unless they run inside tmux or screen.</p>,
        action: "Disconnect and quit",
        run: () => ipc.quit(),
      });
    }) as never);
    return () => {
      removeEventListener("keydown", shortcut);
      removeEventListener("contextmenu", quiet);
    };
  }, []);

  if (fatal) {
    return (
      <div className="boot" data-tauri-drag-region>
        <h1>Patchbay could not start</h1>
        <p>{fatal.message}</p>
        {fatal.hint && <p>{fatal.hint}</p>}
      </div>
    );
  }
  if (!snap) return <div className="boot" data-tauri-drag-region role="status" aria-label="Starting" />;

  const counts: Partial<Record<View, number>> = { hosts: snap.hosts.length, keys: snap.keys.filter((k) => !k.hidden).length, sessions: open };
  return (
    <div className={cx("app", !sidebar && "app-wide")}>
      {sidebar && (
        <nav className="side" aria-label="Main">
          <div className="side-top" data-tauri-drag-region />
          <button type="button" className="side-find" onClick={() => set({ palette: true })}>
            <Icon name="search" size={15} /> Find or connect <kbd>{"\u2318"}K</kbd>
          </button>
          <ul>
            {VIEWS.map((v) => (
              <li key={v.id}>
                <button type="button" aria-current={view === v.id ? "page" : undefined} onClick={() => go(v.id)}>
                  <Icon name={v.id} size={18} />
                  {v.label}
                  {!!counts[v.id] && <span className={cx("count", v.id === "sessions" && "count-live", v.id === "sessions" && waiting && view !== "sessions" && "count-waiting")}>{counts[v.id]}</span>}
                </button>
              </li>
            ))}
          </ul>
          <div className="grow" data-tauri-drag-region />
          <button type="button" className="side-settings" aria-current={view === "settings" ? "page" : undefined} onClick={() => go("settings")}>
            <Icon name="settings" size={18} /> Settings
          </button>
        </nav>
      )}
      <main>
        {view === "overview" && <Overview />}
        {view === "hosts" && <Hosts />}
        {view === "keys" && <Keys />}
        {view === "settings" && <Settings />}
        <Sessions visible={view === "sessions"} />
      </main>
      <HostSheet />
      <Palette />
      <Overlays />
    </div>
  );
}

/** A fault in one screen should never leave an empty window. Open connections are closed by the restart. */
export class CrashScreen extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="boot" data-tauri-drag-region>
        <h1>Something went wrong in this window</h1>
        <p>Your hosts and keys are safe. Restarting the window closes any open sessions.</p>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => void ipc.call("close_all_sessions").finally(() => location.reload())}
        >
          Restart the window
        </button>
      </div>
    );
  }
}
