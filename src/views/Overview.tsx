import { type PointerEvent, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Jack, cordColor, cordPath } from "../components/Jack";
import { dropMenu, hostMenu, plugMenu } from "../components/hostMenu";
import { Icon } from "../components/Icon";
import { Button, Menu, type MenuAt, MenuButton, cx, useSize } from "../components/ui";
import { ago, duration, plural } from "../lib/format";
import { address, byUse, defaultProfile, hostsUsing, statusOf } from "../lib/hosts";
import { advice } from "../lib/keyAdvice";
import { go, liveHosts, set, useStore } from "../lib/store";
import type { Host, Key } from "../lib/types";
import { connectHost } from "../terminal/sessions";

const MOST_HOSTS = 12;
const MOST_KEYS = 10;

interface Point {
  x: number;
  y: number;
}

/** What a host is plugged into: a key, or one of the two neutral sockets. */
const sourceOf = (h: Host) => {
  const p = defaultProfile(h);
  return p.auth === "key" ? (p.keyId ?? "agent") : p.auth;
};

export function Overview() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const welcome = useStore((s) => s.welcome);
  const live = useMemo(() => liveHosts(tabs), [tabs]);
  const hosts = useMemo(() => [...snap.hosts].sort(byUse).slice(0, MOST_HOSTS), [snap.hosts]);
  const keys = useMemo(() => {
    // Put each key near the hosts it opens, so cords cross as little as possible.
    const place = (k: Key) => {
      const at = hosts.map((h, i) => (sourceOf(h) === k.id ? i : -1)).filter((i) => i >= 0);
      return at.length ? at.reduce((a, b) => a + b) / at.length : 1000;
    };
    return snap.keys.filter((k) => !k.hidden).sort((a, b) => place(a) - place(b) || a.name.localeCompare(b.name));
  }, [snap.keys, hosts]);
  const shownKeys = keys.slice(0, MOST_KEYS);
  const usesAgent = hosts.some((h) => sourceOf(h) === "agent");
  const usesPassword = hosts.some((h) => sourceOf(h) === "password");

  return (
    <div className="page overview">
      <header className="page-head" data-tauri-drag-region="deep">
        <h1>Overview</h1>
        <Button tone="primary" icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
      </header>
      {welcome && (
        <div className="notice">
          <p>
            Found {plural(welcome.keys, "key")} on this computer and brought in {plural(welcome.hosts, "host")} from ~/.ssh/config. Nothing in your .ssh folder was changed.
          </p>
          <button type="button" className="link" onClick={() => set({ welcome: null })}>Dismiss</button>
        </div>
      )}
      <Attention keys={keys} />
      {hosts.length || keys.length ? (
        <Bay hosts={hosts} keys={shownKeys} live={live} usesAgent={usesAgent} usesPassword={usesPassword} moreKeys={keys.length - shownKeys.length} moreHosts={snap.hosts.length - hosts.length} />
      ) : (
        <Nothing />
      )}
      <Recent />
    </div>
  );
}

function Nothing() {
  return (
    <div className="empty">
      <svg width="220" height="90" viewBox="0 0 220 90" aria-hidden>
        <path className="empty-cord" d="M20 26C80 86 110 8 168 52" />
        <g transform="translate(10 16)" style={{ color: "var(--cord-1)" }}>
          <circle className="jack-ring" cx="10" cy="10" r="8" />
          <circle className="jack-pin" cx="10" cy="10" r="5.4" />
        </g>
        <circle className="jack-ring" cx="196" cy="60" r="8" style={{ color: "var(--ink-3)" }} />
      </svg>
      <h2>Nothing is plugged in yet</h2>
      <p>Add a server you connect to, and make a key if you do not have one. Your keys stay on this computer.</p>
      <div className="row">
        <Button tone="primary" icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
        <Button icon="key" onClick={() => set({ view: "keys", keyDialog: "generate" })}>Generate a key</Button>
      </div>
    </div>
  );
}

function Attention({ keys }: { keys: Key[] }) {
  const config = useStore((s) => s.config);
  const watch = useStore((s) => s.snap!.settings.watchSshConfig);
  const fresh = watch ? (config?.items.filter((i) => i.state === "new" || i.state === "changed") ?? []) : [];
  const hosts = useStore((s) => s.snap!.hosts);
  const open = keys.filter((k) => k.tooOpen);
  const weak = keys.filter((k) => advice(k)?.weak && hostsUsing(k.id, hosts).length);
  if (!fresh.length && !open.length && !weak.length) return null;
  return (
    <>
      {fresh.length > 0 && (
        <div className="notice">
          <p>{plural(fresh.length, "entry", "entries")} in ~/.ssh/config {fresh.length === 1 ? "is" : "are"} new or changed.</p>
          <button type="button" className="link" onClick={() => set({ view: "settings" })}>Review</button>
        </div>
      )}
      {open.length > 0 && (
        <div className="notice notice-warn">
          <Icon name="warn" />
          <p>
            {open.length === 1 ? `The private key ${open[0].name} can be read by other accounts on this computer.` : `${open.length} private keys can be read by other accounts on this computer.`}
          </p>
          <button type="button" className="link" onClick={() => set({ view: "keys", selectedKey: open[0].id })}>Fix</button>
        </div>
      )}
      {weak.map((k) => (
        <div key={k.id} className="notice notice-warn">
          <Icon name="warn" />
          <p>{k.name}: {advice(k)!.long}</p>
          <button type="button" className="link" onClick={() => set({ replacing: k.id })}>Replace</button>
        </div>
      ))}
    </>
  );
}

interface BayProps {
  hosts: Host[];
  keys: Key[];
  live: Record<string, "connected" | "connecting">;
  usesAgent: boolean;
  usesPassword: boolean;
  moreKeys: number;
  moreHosts: number;
}

/** The patchbay itself: keys on the left, machines on the right, a cord for each pairing. */
function Bay({ hosts, keys, live, usesAgent, usesPassword, moreKeys, moreHosts }: BayProps) {
  const box = useRef<HTMLDivElement>(null);
  const [points, setPoints] = useState<{ plugs: Record<string, Point>; sockets: Record<string, Point> }>({ plugs: {}, sockets: {} });
  const [focus, setFocus] = useState<{ key?: string; host?: string }>({});
  const [drag, setDrag] = useState<{ key: Key; from: Point; to: Point; over: string | null } | null>(null);
  const [menu, setMenu] = useState<{ at: MenuAt; key?: Key; host?: Host } | null>(null);
  const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  const measure = useCallback(() => {
    const b = box.current?.getBoundingClientRect();
    if (!b) return;
    const read = (attr: string) => {
      const out: Record<string, Point> = {};
      for (const el of box.current!.querySelectorAll<HTMLElement>(`[${attr}]`)) {
        const r = el.getBoundingClientRect();
        out[el.getAttribute(attr)!] = { x: r.left - b.left + r.width / 2, y: r.top - b.top + r.height / 2 };
      }
      return out;
    };
    const next = { plugs: read("data-plug"), sockets: read("data-socket") };
    setPoints((old) => (JSON.stringify(old) === JSON.stringify(next) ? old : next));
  }, []);
  useLayoutEffect(measure);
  useSize(box, measure);

  const start = (e: PointerEvent<HTMLButtonElement>, key: Key) => {
    if (e.button !== 0) return;
    const b = box.current!.getBoundingClientRect();
    const from = points.plugs[key.id];
    const begun = { x: e.clientX, y: e.clientY };
    let moved = false;
    const at = (ev: globalThis.PointerEvent) => ({ x: ev.clientX - b.left, y: ev.clientY - b.top });
    const over = (ev: globalThis.PointerEvent) =>
      document.elementsFromPoint(ev.clientX, ev.clientY).map((x) => x.closest<HTMLElement>("[data-host]")).find(Boolean)?.dataset.host ?? null;
    const move = (ev: globalThis.PointerEvent) => {
      if (!moved && Math.hypot(ev.clientX - begun.x, ev.clientY - begun.y) < 5) return;
      moved = true;
      setDrag({ key, from, to: at(ev), over: over(ev) });
    };
    const end = (ev: globalThis.PointerEvent) => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", end);
      removeEventListener("pointercancel", end);
      if (!moved) return; // A click, which opens the menu instead.
      const target = ev.type === "pointerup" ? hosts.find((h) => h.id === over(ev)) : undefined;
      if (target) {
        // The cord stays in the socket while the question is open.
        setDrag({ key, from, to: points.sockets[target.id] ?? at(ev), over: target.id });
        setMenu({ at: { x: ev.clientX + 8, y: ev.clientY + 8 }, key, host: target });
        return;
      }
      // Dropped on nothing: the cord springs back.
      const p0 = at(ev);
      const t0 = performance.now();
      const step = (t: number) => {
        const k = calm() ? 1 : Math.min(1, (t - t0) / 200);
        const q = 1 - (1 - k) ** 3;
        if (k >= 1) setDrag(null);
        else {
          setDrag({ key, from, over: null, to: { x: p0.x + (from.x - p0.x) * q, y: p0.y + (from.y - p0.y) * q } });
          requestAnimationFrame(step);
        }
      };
      requestAnimationFrame(step);
    };
    // On the window, because the list can reorder under the pointer and take the plug with it.
    addEventListener("pointermove", move);
    addEventListener("pointerup", end);
    addEventListener("pointercancel", end);
  };

  const cords = hosts.flatMap((h) => {
    const source = sourceOf(h);
    const a = points.plugs[source];
    const b = points.sockets[h.id];
    if (!a || !b) return [];
    const cord = keys.find((k) => k.id === source)?.cord;
    const lit = focus.key === source || focus.host === h.id;
    return [{ id: h.id, d: cordPath(a.x, a.y, b.x, b.y), cord, neutral: cord === undefined, lit, dim: !!(focus.key || focus.host) && !lit, live: live[h.id] }];
  });

  return (
    <section className={cx("bay", drag && "bay-dragging")} ref={box} aria-label="Keys and the hosts they open">
      <div className="bay-keys">
        <h2>Keys</h2>
        <ul>
          {keys.map((k) => (
            <li key={k.id} onPointerEnter={() => setFocus({ key: k.id })} onPointerLeave={() => setFocus({})}>
              <button type="button" className="bay-key" onClick={() => set({ view: "keys", selectedKey: k.id })}>
                <strong>{k.name}</strong>
                <small>{k.description || [k.algorithm, k.fileName !== k.name && k.fileName].filter(Boolean).join(", ") || "Unknown type"}</small>
              </button>
              <button
                type="button"
                className="bay-plug"
                data-plug={k.id}
                aria-label={`Use ${k.name} for a host`}
                title="Drag to a host to use this key for it"
                onPointerDown={(e) => start(e, k)}
                onFocus={() => setFocus({ key: k.id })}
                onBlur={() => setFocus({})}
                onClick={(e) => {
                  if (drag) return;
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu({ at: { x: r.left, y: r.bottom + 4 }, key: k });
                }}
              >
                <Jack cord={k.cord} state="plug" />
              </button>
            </li>
          ))}
          {usesAgent && <Neutral id="agent" name="SSH agent" note="Keys it is holding" onFocus={setFocus} />}
          {usesPassword && <Neutral id="password" name="Password" note="Typed, or saved in Keychain" onFocus={setFocus} />}
        </ul>
        {moreKeys > 0 && <button type="button" className="link" onClick={() => go("keys")}>{plural(moreKeys, "more key")}</button>}
        {!keys.length && <Button small icon="key" onClick={() => set({ view: "keys", keyDialog: "generate" })}>Generate a key</Button>}
      </div>

      <svg className="cords" aria-hidden>
        {cords.map((c) => (
          <g key={c.id} className={cx("cord", c.lit && "lit", c.dim && "dim", c.live && "live", c.live === "connecting" && "busy", c.neutral && "neutral")} style={{ color: cordColor(c.cord) }}>
            <path className="cord-shade" d={c.d} />
            <path className="cord-line" d={c.d} />
          </g>
        ))}
        {drag && (
          <g className="cord lit" style={{ color: cordColor(drag.key.cord) }}>
            <path className="cord-shade" d={cordPath(drag.from.x, drag.from.y, drag.to.x, drag.to.y)} />
            <path className="cord-line" d={cordPath(drag.from.x, drag.from.y, drag.to.x, drag.to.y)} />
            <circle className="cord-end" cx={drag.to.x} cy={drag.to.y} r="7" />
          </g>
        )}
      </svg>

      <div className="bay-hosts">
        <h2>Hosts</h2>
        <ul>
          {hosts.map((h) => {
            const p = defaultProfile(h);
            const key = keys.find((k) => k.id === sourceOf(h));
            const status = statusOf(h, live);
            return (
              <li
                key={h.id}
                data-host={h.id}
                className={cx("bay-host", drag?.over === h.id && "target", `is-${status}`)}
                onPointerEnter={() => setFocus({ host: h.id })}
                onPointerLeave={() => setFocus({})}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setMenu({ at: { x: e.clientX, y: e.clientY }, host: h });
                }}
              >
                <button type="button" className="bay-open" onClick={() => void connectHost(h.id)} onFocus={() => setFocus({ host: h.id })} onBlur={() => setFocus({})}>
                  <span data-socket={h.id} className="bay-socket">
                    <Jack cord={key?.cord} state={status === "connected" ? "live" : status === "connecting" ? "busy" : status === "failed" ? "failed" : "idle"} />
                  </span>
                  <span className="bay-name">
                    <strong>{h.name}{h.pinned && <Icon name="pin" size={12} />}</strong>
                    <small>{h.description || address(p)}</small>
                  </span>
                  <span className="bay-when">{status === "connected" ? "Connected" : status === "connecting" ? "Connecting" : status === "failed" ? "Failed" : ago(h.lastConnectedAt)}</span>
                  <span className="bay-go">{live[h.id] ? "Show" : "Connect"}</span>
                </button>
                <MenuButton className="icon-btn" label={`More for ${h.name}`} right items={() => hostMenu(h)} />
              </li>
            );
          })}
        </ul>
        {moreHosts > 0 && <button type="button" className="link" onClick={() => go("hosts")}>{plural(moreHosts, "more host")}</button>}
        {!hosts.length && (
          <div className="bay-none">
            <p>No hosts yet. Add one, then drag a key to it.</p>
            <Button small icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
          </div>
        )}
      </div>
      {menu && <Menu at={menu.at} items={menu.key ? (menu.host ? dropMenu(menu.host, menu.key) : plugMenu(menu.key)) : hostMenu(menu.host!)} label="Options" onClose={() => { setMenu(null); setDrag(null); }} />}
    </section>
  );
}

function Neutral({ id, name, note, onFocus }: { id: string; name: string; note: string; onFocus: (f: { key?: string }) => void }) {
  return (
    <li onPointerEnter={() => onFocus({ key: id })} onPointerLeave={() => onFocus({})}>
      <span className="bay-key">
        <strong>{name}</strong>
        <small>{note}</small>
      </span>
      <span className="bay-plug" data-plug={id}><Jack state="plug" /></span>
    </li>
  );
}

function Recent() {
  const { history, hosts, keys } = useStore((s) => s.snap)!;
  const rows = history.slice(0, 6).flatMap((e) => {
    const host = hosts.find((h) => h.id === e.hostId);
    return host ? [{ e, host, key: keys.find((k) => k.id === e.keyId) }] : [];
  });
  if (!rows.length) return null;
  return (
    <section className="recent">
      <h2>Recent connections</h2>
      <table>
        <tbody>
          {rows.map(({ e, host, key }) => (
            <tr key={e.id}>
              <td>{host.name}</td>
              <td className="muted">{key ? key.name : host.profiles.find((p) => p.id === e.profileId)?.name}</td>
              <td className="muted">{ago(e.startedAt)}</td>
              <td className={cx(!e.ok && "bad")}>
                {e.openedIn ? `Opened in ${e.openedIn}` : !e.ok ? e.message : !e.endedAt ? "Open now" : `${duration(e.endedAt - e.startedAt)}${e.message ? `. ${e.message}` : ""}`}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
