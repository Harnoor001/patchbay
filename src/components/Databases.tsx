import { type ReactNode, useEffect, useRef, useState } from "react";
import { KINDS, about, newDatabase, portHere, whereabouts } from "../lib/databases";
import { speaksSsh } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { COMPUTER, VAULT } from "../lib/platform";
import { attempt, choose, get, refresh, set, toast, useStore } from "../lib/store";
import { switchPort } from "../lib/tasks";
import type { AppError, DbKind, DbSignIn, Forward, Host, SavedDatabase, SecretOf } from "../lib/types";
import { openDatabase } from "../terminal/sessions";
import { Icon } from "./Icon";
import { ask } from "./Overlays";
import { Button, Check, Dialog, Field, MenuButton, type MenuItem, SecretInput, Segmented } from "./ui";

/** How long a password stays on screen. */
const SHOWN_FOR = 30_000;

export async function copySecret(what: SecretOf) {
  if ((await attempt(ipc.call("copy_password", { ...what }))).ok) toast("Copied. It leaves the clipboard in a minute.");
}

/** A saved password. It is only here once the owner of the computer has proved who they are. */
export function Secret({ what, name, children }: { what: SecretOf; name: string; children?: ReactNode }) {
  const [text, setText] = useState<string | null>(null);
  const key = JSON.stringify(what);
  useEffect(() => setText(null), [key]);
  useEffect(() => {
    if (text === null) return;
    const t = setTimeout(() => setText(null), SHOWN_FOR);
    return () => clearTimeout(t);
  }, [text]);
  const show = async () => {
    const r = await attempt(ipc.call<string>("show_password", { ...what }));
    if (r.ok) setText(r.value);
  };
  return (
    <>
      {text === null ? (children ?? "Saved") : <code className="shown">{text}</code>}
      <span className="row secret-acts">
        <button type="button" className="link" aria-label={`${text === null ? "Show" : "Hide"} the ${name}`} onClick={() => (text === null ? void show() : setText(null))}>{text === null ? "Show" : "Hide"}</button>
        <button type="button" className="link" aria-label={`Copy the ${name}`} onClick={() => void copySecret(what)}>Copy</button>
      </span>
    </>
  );
}

/** Opens the database's port on this computer, for apps such as TablePlus or a notebook. */
async function openPortOf(d: SavedDatabase) {
  const { snap } = get();
  if (!snap) return;
  const target = d.host;
  const there = snap.forwards.find((f) => f.hostId === d.hostId && f.kind === "local" && f.targetPort === d.port && f.targetHost === target);
  let id = there?.id;
  if (!id) {
    const f: Forward = { id: "", hostId: d.hostId, name: d.name, kind: "local", listenPort: portHere(d.port, snap.forwards.map((x) => x.listenPort)), targetHost: target, targetPort: d.port, fromConfig: false };
    const r = await attempt(ipc.call<Forward>("save_forward", { ...f }));
    if (!r.ok) return;
    await refresh();
    id = r.value.id;
  }
  choose("ports", id);
  switchPort(id, true);
}

export function databaseMenu(d: SavedDatabase): MenuItem[] {
  return [
    { label: "Open", icon: "terminal", run: () => openDatabase(d.id, { another: true }) },
    // Inside a container the port may not be reachable from the server at all.
    ...(d.container ? [] : [{ label: `Use it from this ${COMPUTER}`, icon: "ports" as const, note: "Opens a port", run: () => void openPortOf(d) }]),
    ...(d.hasSavedPassword ? [{ label: "Copy password", icon: "copy" as const, run: () => void copySecret({ of: "database", id: d.id }) }] : []),
    "line",
    { label: "Edit\u2026", icon: "edit", run: () => set({ databaseSheet: { id: d.id } }) },
    {
      label: "Delete\u2026", icon: "trash", danger: true,
      run: () =>
        ask({
          title: `Delete ${d.name}?`,
          body: <p>Patchbay forgets how to open it, and its saved password. The database itself is not changed.</p>,
          action: "Delete entry",
          danger: true,
          run: async () => {
            if ((await attempt(ipc.call("delete_database", { id: d.id }))).ok) await refresh();
          },
        }),
    },
  ];
}

/** The databases of one host. A click opens one and signs in to it. */
export function Databases({ h }: { h: Host }) {
  const all = useStore((s) => s.snap!.databases);
  const mine = all.filter((d) => d.hostId === h.id);
  const add = () => set({ databaseSheet: { hostId: h.id } });
  if (!mine.length) return <button type="button" className="link add-database" onClick={add}>Add a database</button>;
  return (
    <section>
      <h2>Databases</h2>
      <ul className="databases">
        {mine.map((d) => (
          <li key={d.id}>
            <button type="button" className="database" aria-label={`Open ${d.name}`} onClick={() => openDatabase(d.id)}>
              <strong>{d.name}</strong>
              <small>{[about(d), whereabouts(d)].filter(Boolean).join(" ")}{d.signIn === "password" && !d.hasSavedPassword && ", asks for the password"}</small>
            </button>
            <MenuButton className="icon-btn" label={`Options for ${d.name}`} right items={() => databaseMenu(d)} />
          </li>
        ))}
      </ul>
      <button type="button" className="link add-database" onClick={add}>Add another</button>
    </section>
  );
}

export function DatabaseSheet() {
  const sheet = useStore((s) => s.databaseSheet);
  return sheet ? <Form key={sheet.id ?? "new"} id={sheet.id} hostId={sheet.hostId} /> : null;
}

const SIGN_IN: { value: DbSignIn; label: string }[] = [
  { value: "password", label: "Username and password" },
  { value: "system", label: "As a system user" },
  { value: "none", label: "Nothing" },
];

function Form({ id, hostId }: { id?: string; hostId?: string }) {
  const snap = useStore((s) => s.snap)!;
  const old = snap.databases.find((d) => d.id === id);
  const [d, setD] = useState<SavedDatabase>(() => (old ? structuredClone(old) : newDatabase(hostId ?? snap.hosts.find(speaksSsh)?.id ?? "")));
  const [password, setPassword] = useState<string | null>(null);
  const [more, setMore] = useState(!!old && !!(old.container || old.host !== "localhost" || old.port !== KINDS[old.kind].port || old.tls || old.authDatabase));
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const before = useRef(JSON.stringify(d));
  const k = KINDS[d.kind];
  const host = snap.hosts.find((h) => h.id === d.hostId);
  const edit = (c: Partial<SavedDatabase>) => {
    setError(null);
    setD((x) => ({ ...x, ...c }));
  };
  const close = () => {
    const go = () => set({ databaseSheet: null });
    if (JSON.stringify(d) === before.current && !password) return go();
    ask({ title: "Discard your changes?", body: <p>What you entered for this database has not been saved.</p>, action: "Discard changes", danger: true, run: go });
  };
  const ready = !!host && (d.signIn !== "password" || !k.needsName || !!d.username.trim()) && (d.signIn !== "system" || !!d.runAs.trim());
  const save = async (open: boolean) => {
    setBusy(true);
    try {
      const saved = await ipc.call<SavedDatabase>("save_database", { database: d, password });
      await refresh();
      set({ databaseSheet: null });
      if (open) openDatabase(saved.id);
      else choose("hosts", saved.hostId);
    } catch (e) {
      setError(asError(e));
      setBusy(false);
    }
  };
  const says =
    d.signIn === "system"
      ? `Runs ${k.client} on ${host?.name} as ${d.runAs.trim() || k.system}${d.container ? `, inside ${d.container}` : ", through sudo. Your sudo password is entered for you if it is saved"}.`
      : `Connects to ${host?.name}, runs ${k.client} there${d.container ? ` inside ${d.container}` : ""}${d.signIn === "password" ? " and enters the password for you" : ""}.`;
  const plain = { spellCheck: false, autoCapitalize: "off", autoCorrect: "off", autoComplete: "off" } as const;
  return (
    <Dialog
      side
      title={old ? `Edit ${old.name}` : "New database"}
      onClose={close}
      busy={busy}
      footer={<><Button onClick={() => void save(false)} disabled={!ready || busy}>Save</Button><Button tone="primary" disabled={!ready} busy={busy} onClick={() => void save(true)}>Save and open</Button></>}
    >
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (ready && !busy) void save(true); }}>
        <Field label="Server" wide>{(i) => <select id={i} className="input" value={d.hostId} onChange={(e) => edit({ hostId: e.target.value })}>{snap.hosts.filter(speaksSsh).map((h) => <option key={h.id} value={h.id}>{h.name}</option>)}</select>}</Field>
        <Field label="Kind" hint={d.kind === "mysql" ? "For MariaDB too." : undefined} wide>
          {() => (
            <Segmented
              label="Kind"
              value={d.kind}
              options={(Object.keys(KINDS) as DbKind[]).map((v) => ({ value: v, label: KINDS[v].label }))}
              onChange={(kind) => edit({ kind, port: d.port === k.port ? 0 : d.port, ...(d.runAs === k.system && { runAs: KINDS[kind].system }), ...(!KINDS[kind].tls && { tls: false }) })}
            />
          )}
        </Field>
        <Field label="Sign in with" wide>
          {() => <Segmented label="Sign in with" value={d.signIn} options={SIGN_IN} onChange={(signIn) => edit({ signIn, ...(signIn === "system" && !d.runAs && { runAs: k.system }) })} />}
        </Field>
        {d.signIn === "system" && (
          <Field label="User of the server" hint={`For what you would open with: sudo -u ${d.runAs.trim() || k.system} ${k.client}`} wide>
            {(i, x) => <input id={i} aria-describedby={x} className="input mono" value={d.runAs} maxLength={64} {...plain} onChange={(e) => edit({ runAs: e.target.value })} />}
          </Field>
        )}
        {d.signIn === "password" && (
          <>
            <Field label="Username" wide>{(i) => <input id={i} className="input mono" value={d.username} maxLength={128} placeholder={k.needsName ? "app" : "Optional"} {...plain} onChange={(e) => edit({ username: e.target.value })} />}</Field>
            <Field label="Password" hint={password ? `Will be saved in ${VAULT}.` : d.hasSavedPassword ? `Saved in ${VAULT}. Type a new one to replace it.` : `Kept in ${VAULT}. Leave empty to be asked each time.`} wide>
              {(i, x) => (
                <div className="row nowrap">
                  <SecretInput id={i} describedBy={x} value={password ?? ""} placeholder={d.hasSavedPassword ? "Saved" : ""} onChange={(v) => { setError(null); setPassword(v || null); }} />
                  {d.hasSavedPassword && <Button onClick={() => { setPassword(""); setD((o) => ({ ...o, hasSavedPassword: false })); }}>Forget</Button>}
                </div>
              )}
            </Field>
          </>
        )}
        <Field label={k.database} wide>{(i) => <input id={i} className="input mono" value={d.database} maxLength={128} placeholder={d.kind === "redis" ? "0" : `Optional, such as ${k.example}`} {...plain} onChange={(e) => edit({ database: e.target.value })} />}</Field>
        <Field label="Name" wide>{(i) => <input id={i} className="input" value={d.name} maxLength={80} placeholder={d.database.trim() || k.label} onChange={(e) => edit({ name: e.target.value })} />}</Field>
        <div className="field-wide">
          <button type="button" className="disclosure" aria-expanded={more} onClick={() => setMore(!more)}><Icon name={more ? "down" : "right"} size={14} /> It runs in a container or on another machine</button>
        </div>
        {more && (
          <>
            <Field label="Container" hint={`Its name in Docker or Podman, if ${k.client} is to run inside it.`} wide>{(i, x) => <input id={i} aria-describedby={x} className="input mono" value={d.container} maxLength={128} placeholder="shop-db-1" {...plain} onChange={(e) => edit({ container: e.target.value })} />}</Field>
            <div className="address field-wide">
              <Field label="Address, as seen from there">{(i) => <input id={i} className="input mono" value={d.host} placeholder="localhost" {...plain} onChange={(e) => edit({ host: e.target.value })} />}</Field>
              <Field label="Port">{(i) => <input id={i} className="input mono" inputMode="numeric" value={d.port || ""} placeholder={String(k.port)} onChange={(e) => edit({ port: Math.min(65535, Number(e.target.value.replace(/\D/g, "")) || 0) })} />}</Field>
            </div>
            {d.kind === "mongodb" && d.signIn === "password" && <Field label="Database the user was made in" wide>{(i) => <input id={i} className="input mono" value={d.authDatabase} maxLength={128} placeholder="admin" {...plain} onChange={(e) => edit({ authDatabase: e.target.value })} />}</Field>}
            {k.tls && <div className="field-wide checks"><Check checked={d.tls} onChange={(tls) => edit({ tls })}>Connect to it with TLS</Check></div>}
          </>
        )}
        {ready && <p className="field-wide port-says"><Icon name="database" size={15} /> <span>{says}</span></p>}
        {error && <div className="failure field-wide" role="alert"><h3>{error.message}</h3>{error.hint && <p>{error.hint}</p>}</div>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}
