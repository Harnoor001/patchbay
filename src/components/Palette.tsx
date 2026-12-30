import { useEffect, useMemo, useRef, useState } from "react";
import { address, byUse, filterHosts, NO_FILTERS, rank } from "../lib/hosts";
import { ipc } from "../lib/ipc";
import { attempt, go, saveSettings, set, toast, useStore } from "../lib/store";
import { closeTab, connectHost } from "../terminal/sessions";
import { Icon, type IconName } from "./Icon";
import { Jack } from "./Jack";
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
      const live = tabs.find((t) => t.hostId === h.id && t.state !== "ended");
      for (const p of h.profiles) {
        const main = p.id === h.defaultProfileId;
        if (!main && !q) continue;
        out.push({
          id: h.id + p.id, label: main ? h.name : `${h.name}, ${p.name}`, note: address(p), verb: live && main ? "Show" : "Connect",
          mark: <Jack size={17} cord={p.auth === "key" ? cord(p.keyId) : null} state={live && main ? "live" : "idle"} />,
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
          id: k.id, label: `Copy public key ${k.name}`, note: k.description, verb: "Copy", mark: <Jack size={17} cord={k.cord} state="plug" />, score: r,
          run: async () => {
            if ((await attempt(ipc.call("copy_public_key", { id: k.id, form: "line" }))).ok) toast(`Copied the public key of ${k.name}.`);
          },
        });
      }
    }
    command("Overview", "overview", () => go("overview"));
    command("Hosts", "hosts", () => go("hosts"));
    command("SSH keys", "keys", () => go("keys"));
    command("Active sessions", "sessions", () => go("sessions"));
    command("Settings", "settings", () => go("settings"));
    command("New host", "plus", () => set({ sheet: { host: null } }), "Open");
    command("Generate a key", "key", () => set({ view: "keys", keyDialog: "generate" }), "Open");
    command("Dark theme", "settings", () => saveSettings((s) => ({ ...s, theme: "dark" })), "Switch");
    command("Light theme", "settings", () => saveSettings((s) => ({ ...s, theme: "light" })), "Switch");
    command("Close ended sessions", "close", () => tabs.filter((t) => t.state === "ended").forEach((t) => closeTab(t.id)), "Close");
    return out.sort((a, b) => b.score - a.score).slice(0, 40);
  }, [q, snap, tabs]);

  useEffect(() => setAt(0), [q]);
  useEffect(() => list.current?.children[at]?.scrollIntoView({ block: "nearest" }), [at]);
  const run = (i: Item | undefined, another: boolean) => {
    if (!i) return;
    close();
    i.run(another);
  };

  return (
    <dialog ref={ref} className="palette" aria-label="Find or connect" onCancel={(e) => { e.preventDefault(); close(); }} onClick={(e) => e.target === ref.current && close()}>
      <div className="palette-in">
        <div className="palette-search">
          <Icon name="search" size={18} />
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
              else if (e.key === "Enter") run(items[at], e.metaKey);
              else return;
              e.preventDefault();
            }}
          />
        </div>
        {items.length ? (
          <ul id="palette-list" role="listbox" ref={list}>
            {items.map((i, n) => (
              <li key={i.id} id={`p-${n}`} role="option" aria-selected={n === at} className={cx(n === at && "on")} onPointerMove={() => setAt(n)} onClick={(e) => run(i, e.metaKey)}>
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
