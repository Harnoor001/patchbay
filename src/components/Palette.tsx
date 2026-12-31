import { useEffect, useMemo, useRef, useState } from "react";
import { openAccess } from "../lib/access";
import { KINDS } from "../lib/databases";
import { NO_FILTERS, address, byUse, defaultProfile, filterHosts, hasFiles, rank, speaksSsh } from "../lib/hosts";
import { ipc } from "../lib/ipc";
import { COMPUTER, isMac } from "../lib/platform";
import { attempt, go, saveSettings, set, toast, useStore } from "../lib/store";
import { portKey, switchPort } from "../lib/tasks";
import { closeTab, connectHost, isTerminal, openDatabase, openFiles, openLocal, openStatus, session, showTab } from "../terminal/sessions";
import { Icon, type IconName } from "./Icon";
import { Cursor } from "./Cursor";
import { cx } from "./ui";

interface Item {
  id: string;
  label: string;
  note?: string;
  mark: React.ReactNode;
  verb: string;
  run: (another: boolean) => void;
  score: number;
}

export function Palette() {
  const open = useStore((s) => s.palette);
  return open ? <Inner /> : null;
}

function Inner() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.activeTab);
  const tasks = useStore((s) => s.tasks);
  const [q, setQ] = useState("");
  const [at, setAt] = useState(0);
  const ref = useRef<HTMLDialogElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const close = () => set({ palette: false });
  useEffect(() => ref.current?.showModal(), []);

  const items = useMemo(() => {
    const cord = (id: string | null) => snap.keys.find((k) => k.id === id)?.cord;
    const out: Item[] = [];
    for (const h of filterHosts([...snap.hosts].sort(byUse), { ...NO_FILTERS, text: q }, snap.keys, snap.workspaces, {})) {
      const live = tabs.find((t) => t.hostId === h.id && t.pane.kind === "shell" && t.state !== "ended");
      for (const p of h.profiles) {
        const main = p.id === h.defaultProfileId;
        if (!main && !q) continue;
        out.push({
          id: h.id + p.id, label: main ? h.name : `${h.name}, ${p.name}`, note: address(p), verb: live && main ? "Show" : "Connect",
          mark: <Cursor cord={p.auth === "key" ? cord(p.keyId) : null} state={live && main ? "live" : "idle"} />,
          run: (another) => void connectHost(h.id, { profileId: p.id, another }), score: 10 + rank(h.name, q) + (main ? 0.5 : 0),
        });
      }
    }
    const command = (label: string, icon: IconName, run: () => void, verb = "Go") => {
      const r = rank(label, q);
      if (q && r) out.push({ id: label, label, mark: <Icon name={icon} />, verb, run, score: r });
    };
    for (const k of snap.keys.filter((k) => !k.hidden)) {
      const r = Math.max(rank(k.name, q), rank(k.description, q), rank(`Copy public key ${k.name}`, q));
      if (q && r) {
        out.push({
          id: k.id, label: `Copy public key ${k.name}`, note: k.description, verb: "Copy", mark: <Cursor cord={k.cord} state="live" />, score: r,
          run: async () => {
            if ((await attempt(ipc.call("copy_public_key", { id: k.id, form: "line" }))).ok) toast(`Copied the public key of ${k.name}.`);
          },
        });
      }
    }
    // More about one host, once it is clear which one is meant.
    for (const h of q ? filterHosts(snap.hosts.filter((h) => hasFiles(defaultProfile(h))), { ...NO_FILTERS, text: q.replace(/\b(files|server|status)\b/gi, " ") }, snap.keys, snap.workspaces, {}) : []) {
      const score = (label: string) => Math.max(rank(label, q), rank(h.name, q) ? 0.6 : 0);
      out.push({ id: `files ${h.id}`, label: `Files on ${h.name}`, mark: <Icon name="folder" />, verb: "Open", run: () => openFiles(h.id), score: score(`Files on ${h.name}`) });
      if (!speaksSsh(h)) continue;
      out.push({ id: `server ${h.id}`, label: `Status of ${h.name}`, mark: <Icon name="gauge" />, verb: "Open", run: () => openStatus(h.id), score: score(`Status of ${h.name}`) });
      out.push({ id: `access ${h.id}`, label: `Who can get in to ${h.name}`, mark: <Icon name="lock" />, verb: "Open", run: () => openAccess(h), score: score(`Who can get in to ${h.name}`) });
    }
    const terminal = tabs.find((t) => t.id === active && t.state === "connected" && isTerminal(t));
    for (const c of snap.commands) {
      if (terminal) command(`Type ${c.name}`, "enter", () => (go("sessions"), session(terminal.id).insert(c.command)), "Type");
      command(`Run ${c.name} on hosts`, "commands", () => set({ runSheet: { name: c.name, command: c.command } }), "Choose");
    }
    for (const d of snap.databases) {
      const host = snap.hosts.find((h) => h.id === d.hostId)?.name;
      command(`${d.name}, ${KINDS[d.kind].label} on ${host}`, "database", () => openDatabase(d.id), "Open");
    }
    for (const f of snap.forwards) {
      const t = tasks[portKey(f.id)];
      const on = !!t && (t.state !== "ended" || !!t.again);
      const host = snap.hosts.find((h) => h.id === f.hostId)?.name;
      command(`${on ? "Close" : "Open"} ${f.name || `port ${f.listenPort}`} on ${host}`, "ports", () => (go("ports"), switchPort(f.id, !on)), on ? "Close" : "Open");
    }
    command(`Terminal on this ${COMPUTER}`, "laptop", () => void openLocal(), "Open");
    command("Ports", "ports", () => go("ports"));
    command("Commands", "commands", () => go("commands"));
    command("New database", "database", () => set({ databaseSheet: {} }), "Open");
    command("New port", "ports", () => set({ portSheet: {} }), "Open");
    command("Run a command on several hosts", "commands", () => set({ runSheet: { name: "", command: "" } }), "Choose");
    command("Hosts", "hosts", () => go("hosts"));
    command("Copy files", "folder", () => go("files"));
    command("Access: who can get in", "lock", () => go("access"));
    command("SSH keys", "keys", () => go("keys"));
    if (active) command("Active sessions", "sessions", () => showTab(active));
    command("Settings", "settings", () => go("settings"));
    command("New host", "plus", () => set({ sheet: { host: null } }), "Open");
    command("Generate a key", "key", () => set({ view: "keys", keyDialog: "generate" }), "Open");
    command("Dark theme", "settings", () => saveSettings((s) => ({ ...s, theme: "dark" })), "Switch");
    command("Light theme", "settings", () => saveSettings((s) => ({ ...s, theme: "light" })), "Switch");
    command("Close ended sessions", "close", () => tabs.filter((t) => t.state === "ended" && !t.resting).forEach((t) => closeTab(t.id)), "Close");
    return out.filter((i) => !q || i.score > 0).sort((a, b) => b.score - a.score).slice(0, 40);
  }, [q, snap, tabs, active, tasks]);

  useEffect(() => setAt(0), [q]);
  useEffect(() => void list.current?.children[at]?.scrollIntoView({ block: "nearest" }), [at]);
  const run = (i: Item | undefined, another: boolean) => {
    if (!i) return;
    close();
    i.run(another);
  };

  return (
    <dialog ref={ref} className="palette" aria-label="Find or connect" onCancel={(e) => { e.preventDefault(); close(); }} onClick={(e) => e.target === ref.current && close()}>
      <div className="palette-in">
        <div className="palette-search">
          <input
            autoFocus
            role="combobox"
            aria-expanded
            aria-controls="palette-list"
            aria-activedescendant={items[at] ? `p-${at}` : undefined}
            aria-label="Find a host, key or command"
            placeholder="Connect to a host, or find a key or command"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") setAt((i) => Math.min(i + 1, items.length - 1));
              else if (e.key === "ArrowUp") setAt((i) => Math.max(i - 1, 0));
              else if (e.key === "Enter") run(items[at], isMac ? e.metaKey : e.ctrlKey);
              else return;
              e.preventDefault();
            }}
          />
        </div>
        {items.length ? (
          <ul id="palette-list" role="listbox" ref={list}>
            {items.map((i, n) => (
              <li key={i.id} id={`p-${n}`} role="option" aria-selected={n === at} className={cx(n === at && "on")} onPointerMove={() => setAt(n)} onClick={(e) => run(i, isMac ? e.metaKey : e.ctrlKey)}>
                <span className="menu-mark">{i.mark}</span>
                <span className="palette-label">{i.label}</span>
                {i.note && <small>{i.note}</small>}
                <span className="palette-verb">{i.verb}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="palette-none">{q ? `Nothing matches \u201c${q}\u201d.` : "Add a host to connect to it from here."}</p>
        )}
      </div>
    </dialog>
  );
}
