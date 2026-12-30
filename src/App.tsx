import { Component, type ReactNode, useEffect, useLayoutEffect, useMemo } from "react";
import { HostSheet } from "./components/HostSheet";
import { Icon } from "./components/Icon";
import { JackDefs } from "./components/Jack";
import { nextSize } from "./lib/finish";
import { KeyDialogs } from "./components/KeyDialogs";
import { ask, Overlays } from "./components/Overlays";
import { Palette } from "./components/Palette";
import { cx } from "./components/ui";
import { plural } from "./lib/format";
import { ipc } from "./lib/ipc";
import { type View, get, go, saveSettings, set, toast, toastError, useStore } from "./lib/store";
import { openPorts } from "./lib/tasks";
import type { Dropped } from "./lib/types";
import { activeGroup, isTerminal, link, openLocal, showTab, splitPane, stepPane, stepTab, togglePane, typeInAll } from "./terminal/sessions";
import { CommandSheet, Commands, RunSheet } from "./views/Commands";
import { dropTarget } from "./views/Files";
import { Hosts } from "./views/Hosts";
import { Keys, offerImport } from "./views/Keys";
import { Overview } from "./views/Overview";
import { PortSheet, Ports } from "./views/Ports";
import { Sessions, requestClose } from "./views/Sessions";
import { Settings } from "./views/Settings";

const VIEWS: { id: View; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "hosts", label: "Hosts" },
  { id: "keys", label: "SSH keys" },
  { id: "sessions", label: "Active sessions" },
  { id: "ports", label: "Ports" },
  { id: "commands", label: "Commands" },
];

/** With a terminal in front it is the terminal's text that grows, and everywhere else the interface. */
const zoom = (by: number | null) => {
  if (get().view === "sessions" && get().activeTab) saveSettings((s) => ({ ...s, terminal: { ...s.terminal, fontSize: by === null ? 13 : Math.min(32, Math.max(8, s.terminal.fontSize + by)) } }));
  else saveSettings((s) => ({ ...s, interfaceSize: by === null ? 100 : nextSize(s.interfaceSize, by) }));
};

/** Opening the sessions puts the keyboard in the terminal that was used last. */
const showSessions = () => {
  const { activeTab } = get();
  if (activeTab) showTab(activeTab);
  else go("sessions");
};

const COMMANDS: Record<string, () => void> = {
  "new-host": () => set({ sheet: { host: null } }),
  "new-key": () => set({ view: "keys", keyDialog: "generate" }),
  palette: () => set((s) => ({ palette: !s.palette })),
  settings: () => go("settings"),
  overview: () => go("overview"),
  hosts: () => go("hosts"),
  keys: () => go("keys"),
  sessions: showSessions,
  ports: () => go("ports"),
  commands: () => go("commands"),
  local: () => void openLocal(),
  "split-right": () => splitPane("row"),
  "split-down": () => splitPane("column"),
  "next-pane": () => get().view === "sessions" && stepPane(1),
  "previous-pane": () => get().view === "sessions" && stepPane(-1),
  "type-in-all": () => {
    const g = activeGroup();
    if (get().view !== "sessions" || !g) return;
    if (get().tabs.filter((t) => t.group === g.id && isTerminal(t)).length < 2 && !g.typeInAll) toast("Split the tab first, then you can type in all its terminals at once.");
    else typeInAll();
  },
  files: () => togglePane("files"),
  server: () => togglePane("server"),
  sidebar: () => set((s) => ({ sidebar: !s.sidebar })),
  "next-tab": () => stepTab(1),
  "previous-tab": () => stepTab(-1),
  "close-tab": () => {
    const { view, activeTab } = get();
    if (view === "sessions" && activeTab) requestClose([activeTab]);
  },
  reconnect: () => {
    const { activeTab, tabs } = get();
    const t = tabs.find((x) => x.id === activeTab);
    if (t?.state === "ended") void link(t.id).connect();
  },
  disconnect: () => {
    const { activeTab } = get();
    if (activeTab) link(activeTab).disconnect();
  },
  find: () => {
    if (get().view === "sessions") dispatchEvent(new Event("patchbay:find"));
  },
  "enter-password": () => dispatchEvent(new Event("patchbay:password")),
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
  k: "palette", t: "palette", d: "split-right", n: "new-host", ",": "settings", w: "close-tab", r: "reconnect", b: "sidebar", f: "find", enter: "enter-password",
  "=": "zoom-in", "+": "zoom-in", "-": "zoom-out", "0": "zoom-reset", "]": "next-pane", "[": "previous-pane",
};
const SHIFTED: Record<string, string> = {
  n: "new-key", t: "local", d: "split-down", f: "files", i: "server", "]": "next-tab", "[": "previous-tab", "}": "next-tab", "{": "previous-tab", "+": "zoom-in",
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
    const g = get().groups[Number(e.key) - 1];
    if (g) {
      e.preventDefault();
      showTab(g.front);
    }
    return;
  }
  // With Option held, the key itself says more than the letter it makes.
  const key = e.altKey ? e.code.replace(/^Key/, "").toLowerCase() : e.key.toLowerCase();
  const id = e.altKey ? { i: "type-in-all" }[key] : (mac && e.shiftKey ? SHIFTED : KEYS)[key];
  if (!id || (id === "find" && get().view !== "sessions")) return;
  if (id === "enter-password" && !(get().view === "sessions" && get().tabs.find((t) => t.id === get().activeTab)?.asks)) return;
  e.preventDefault();
  run(id);
}

function useTheme() {
  const theme = useStore((s) => s.snap?.settings.theme ?? "system");
  const finish = useStore((s) => s.snap?.settings.finish ?? "ultramarine");
  const size = useStore((s) => s.snap?.settings.interfaceSize ?? 100);
  useLayoutEffect(() => {
    document.documentElement.dataset.finish = finish;
  }, [finish]);
  useLayoutEffect(() => {
    document.documentElement.style.fontSize = `${(16 * size) / 100}px`;
    dispatchEvent(new Event("resize")); // Whatever is measured in pixels is measured again.
  }, [size]);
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
  const tasks = useStore((s) => s.tasks);
  const open = useMemo(() => tabs.filter((t) => t.state !== "ended").length, [tabs]);
  const ports = openPorts(tasks);
  const waiting = tabs.some((t) => t.prompts.length > 0);

  useEffect(() => {
    addEventListener("keydown", shortcut);
    // The browser's own menu offers Reload, which would drop every session.
    const quiet = (e: MouseEvent) => !(e.target as HTMLElement).closest("input, textarea") && e.preventDefault();
    addEventListener("contextmenu", quiet);
    ipc.on("menu", ((id: string) => run(id)) as never);
    ipc.on("dragging", ((dragging: boolean) => set({ dragging })) as never);
    ipc.on("dropped", ((d: Dropped) => {
      set({ dragging: false });
      const files = dropTarget();
      if (files) dispatchEvent(new CustomEvent("patchbay:upload", { detail: { tabId: files.id, token: d.token } }));
      else if (d.key) offerImport(d.key);
      else if (d.error) toastError(d.error);
    }) as never);
    ipc.on("close-requested", (() => {
      const n = get().tabs.filter((t) => t.state !== "ended").length;
      const p = openPorts(get().tasks);
      if (!(n + p) || !get().snap?.settings.confirmClose) return void ipc.quit();
      ask({
        title: `Quit with ${[n && plural(n, "open session"), p && plural(p, "open port")].filter(Boolean).join(" and ")}?`,
        body: <p>{n > 0 && <>Programs running in {n === 1 ? "it" : "them"} will stop, unless they run inside tmux or screen. </>}{p > 0 && <>What uses the open {p === 1 ? "port" : "ports"} loses its connection.</>}</p>,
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

  const counts: Partial<Record<View, number>> = { hosts: snap.hosts.length, keys: snap.keys.filter((k) => !k.hidden).length, sessions: open, ports };
  const live = (v: View) => v === "sessions" || v === "ports";
  const asking: Partial<Record<View, boolean>> = {
    sessions: waiting,
    ports: Object.entries(tasks).some(([k, t]) => k.startsWith("port:") && t.prompts.length > 0),
    commands: Object.entries(tasks).some(([k, t]) => k.startsWith("run:") && t.prompts.length > 0),
  };
  return (
    <div className={cx("app", !sidebar && "app-wide")}>
      <JackDefs />
      {sidebar && (
        <nav className="side" aria-label="Main">
          <div className="side-top" data-tauri-drag-region />
          <button type="button" className="side-find" onClick={() => set({ palette: true })}>
            <Icon name="search" size={15} /> Find or connect <kbd>{"\u2318"}K</kbd>
          </button>
          <ul>
            {VIEWS.map((v) => (
              <li key={v.id}>
                <button type="button" aria-current={view === v.id ? "page" : undefined} onClick={() => (v.id === "sessions" ? showSessions() : go(v.id))}>
                  <Icon name={v.id} size={18} />
                  {v.label}
                  {counts[v.id] ? <span className={cx("count", live(v.id) && "count-live", asking[v.id] && view !== v.id && "count-waiting")}>{counts[v.id]}</span> : asking[v.id] && view !== v.id && <span className="count count-live count-waiting">!</span>}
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
        {view === "ports" && <Ports />}
        {view === "commands" && <Commands />}
        {view === "settings" && <Settings />}
        <Sessions visible={view === "sessions"} />
      </main>
      <HostSheet />
      <PortSheet />
      <CommandSheet />
      <RunSheet />
      <KeyDialogs />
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
