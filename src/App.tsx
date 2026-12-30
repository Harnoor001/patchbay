import { Component, type ReactNode, useEffect, useLayoutEffect } from "react";
import { DatabaseSheet } from "./components/Databases";
import { HostSheet } from "./components/HostSheet";
import { Cursor } from "./components/Cursor";
import { KeyDialogs } from "./components/KeyDialogs";
import { ask, Overlays } from "./components/Overlays";
import { Palette } from "./components/Palette";
import { CORDS } from "./lib/cords";
import { listAt, upload, within } from "./lib/copies";
import { list, plural } from "./lib/format";
import { ipc } from "./lib/ipc";
import { type View, choose, get, go, openSessions, saveSettings, set, toast, toastError, useStore } from "./lib/store";
import { nextSize } from "./lib/sizes";
import { openPorts } from "./lib/tasks";
import type { Dropped } from "./lib/types";
import { reasons } from "./lib/watch";
import { activeGroup, isTerminal, link, openAbout, openLocal, showTab, splitPane, stepPane, stepTab, togglePane, typeInAll } from "./terminal/sessions";
import { CommandSheet, Commands, RunSheet } from "./views/Commands";
import { dropTarget } from "./views/Files";
import { CopyOverlays, FilesPage } from "./views/FilesPage";
import { Hosts } from "./views/Hosts";
import { Keys, offerImport } from "./views/Keys";
import { Access } from "./views/Access";
import { PortSheet, Ports } from "./views/Ports";
import { Sessions, Tabs, requestClose } from "./views/Sessions";
import { Settings } from "./views/Settings";

const VIEWS: { id: View; label: string }[] = [
  { id: "hosts", label: "Hosts" },
  { id: "files", label: "Files" },
  { id: "keys", label: "Keys" },
  { id: "access", label: "Access" },
  { id: "ports", label: "Ports" },
  { id: "commands", label: "Commands" },
  { id: "settings", label: "Settings" },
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
  else toast("No session is open. Choose a host to connect to it.");
};

const COMMANDS: Record<string, () => void> = {
  "new-host": () => set({ sheet: { host: null } }),
  "new-key": () => set({ view: "keys", keyDialog: "generate" }),
  palette: () => set((s) => ({ palette: !s.palette })),
  settings: () => go("settings"),
  hosts: () => go("hosts"),
  copy: () => go("files"),
  keys: () => go("keys"),
  access: () => go("access"),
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
    if (get().view === "sessions" || get().view === "files") dispatchEvent(new Event("patchbay:find"));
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
  k: "palette", t: "palette", d: "split-right", n: "new-host", ",": "settings", w: "close-tab", r: "reconnect", f: "find", enter: "enter-password",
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
  if (!id || (id === "find" && get().view !== "sessions" && get().view !== "files")) return;
  if (id === "enter-password" && !(get().view === "sessions" && get().tabs.find((t) => t.id === get().activeTab)?.asks)) return;
  e.preventDefault();
  run(id);
}

function useTheme() {
  const theme = useStore((s) => s.snap?.settings.theme ?? "system");
  const size = useStore((s) => s.snap?.settings.interfaceSize ?? 100);
  useLayoutEffect(() => {
    document.documentElement.style.fontSize = `${(16 * size) / 100}px`;
    dispatchEvent(new Event("resize")); // Whatever is measured in pixels is measured again.
  }, [size]);
  useLayoutEffect(() => {
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const t = theme === "system" ? (dark.matches ? "dark" : "light") : theme;
      document.documentElement.dataset.theme = t;
      CORDS[t].forEach((c, i) => document.documentElement.style.setProperty(`--cord-${i}`, c));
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
  const newer = useStore((s) => s.newer);
  const view = useStore((s) => s.view);
  useTheme();
  const tasks = useStore((s) => s.tasks);
  const ports = openPorts(tasks);

  useEffect(() => {
    addEventListener("keydown", shortcut);
    // The browser's own menu offers Reload, which would drop every session.
    const quiet = (e: MouseEvent) => !(e.target as HTMLElement).closest("input, textarea") && e.preventDefault();
    addEventListener("contextmenu", quiet);
    ipc.on("menu", ((id: string) => run(id)) as never);
    // Files from the Finder. In a tab they go to its list of files wherever they are let go.
    const landing = (at?: { x: number; y: number } | null) => {
      const fallback = dropTarget();
      return (at && listAt(at.x, at.y, null)) || (fallback ? { tabId: fallback.id, folder: null } : null);
    };
    ipc.on("dragging", ((at: { x: number; y: number } | null) => set(at ? { carrying: { from: null, names: [], ...at }, over: landing(at) } : { carrying: null, over: null })) as never);
    ipc.on("dropped", ((d: Dropped) => {
      const over = landing(d.at);
      set({ carrying: null, over: null });
      const to = get().tabs.find((t) => t.id === over?.tabId);
      if (to?.path) void upload(to, over!.folder === null ? to.path : within(to.path, over!.folder), { token: d.token });
      else if (get().view === "files") toast("Let go over the files of a server to copy them there.");
      else if (d.key) offerImport(d.key);
      else if (d.error) toastError(d.error);
    }) as never);
    const about = (e: Event) => openAbout((e as CustomEvent<string>).detail);
    addEventListener("patchbay:about", about);
    ipc.on("notified", ((id: string) => openAbout(id)) as never);
    ipc.on("close-requested", (() => {
      const n = openSessions(get().tabs);
      const p = openPorts(get().tasks);
      const watched = Object.entries(get().watches).map(([id, w]) => `${list(reasons(w))} on ${get().snap?.hosts.find((h) => h.id === id)?.name}`);
      if (!(n + p + watched.length) || !get().snap?.settings.confirmClose) return void ipc.quit();
      ask({
        title: n + p ? `Quit with ${[n && plural(n, "open session"), p && plural(p, "open port")].filter(Boolean).join(" and ")}?` : "Quit and stop watching?",
        body: <p>{watched.length > 0 && <>You will not be told about {list(watched)}. </>}{n > 0 && <>Programs running in {n === 1 ? "it" : "them"} will stop, unless they run inside tmux or screen. </>}{p > 0 && <>What uses the open {p === 1 ? "port" : "ports"} loses its connection.</>}</p>,
        action: n + p ? "Disconnect and quit" : "Quit",
        run: () => ipc.quit(),
      });
    }) as never);
    return () => {
      removeEventListener("keydown", shortcut);
      removeEventListener("contextmenu", quiet);
      removeEventListener("patchbay:about", about);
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

  const asks = (kind: string) => Object.entries(tasks).some(([k, t]) => k.startsWith(kind) && t.prompts.length > 0);
  /** Something on another page is open, or waits for an answer there. */
  const mark = (v: View) => (v === "hosts" && asks("watch:") ? "busy" : null) || (v === "ports" && (asks("port:") ? "busy" : ports ? "live" : null)) || (v === "access" && view !== v && asks("access:") ? "busy" : null) || (v === "commands" && view !== v && asks("run:") ? "busy" : null);
  return (
    <div className="app">
      <header className="bar" data-tauri-drag-region="deep">
        <nav aria-label="Main">
          {VIEWS.map((v) => {
            const state = mark(v.id);
            return (
              <button key={v.id} type="button" aria-current={view === v.id ? "page" : undefined} aria-description={state ? (state === "busy" ? "Needs you" : plural(ports, "open port")) : undefined} onClick={() => go(v.id)}>
                {v.label}{state && <Cursor state={state} />}
              </button>
            );
          })}
          {newer && <button type="button" className="newer" onClick={() => choose("settings", "updates")}>Update to {newer.version}</button>}
        </nav>
        <Tabs />
      </header>
      <main>
        {view === "hosts" && <Hosts />}
        {view === "keys" && <Keys />}
        {view === "access" && <Access />}
        {view === "ports" && <Ports />}
        {view === "commands" && <Commands />}
        {view === "settings" && <Settings />}
        <FilesPage visible={view === "files"} />
        <Sessions visible={view === "sessions"} />
      </main>
      <HostSheet />
      <PortSheet />
      <DatabaseSheet />
      <CommandSheet />
      <RunSheet />
      <KeyDialogs />
      <Palette />
      <CopyOverlays />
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
