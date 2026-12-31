import { useEffect, useMemo, useState } from "react";
import { Databases, Secret } from "../components/Databases";
import type { CursorState } from "../components/Cursor";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Acts, Address, Fact, Facts, type Name, Page } from "../components/Page";
import { hostMenu, keyMenu } from "../components/hostMenu";
import { Button, Dialog, Menu, type MenuAt, MenuButton, type MenuItem, cx } from "../components/ui";
import { ago, duration, list, plural } from "../lib/format";
import { leave } from "../lib/glide";
import { AUTH_LABEL, type Filters, NO_FILTERS, PROTOCOL_LABEL, STATUS_LABEL, type Status, address, allTags, byUse, defaultProfile, filterHosts, hostsUsing, isFtp, isOpen, isSsh, portName, rank, statusOf } from "../lib/hosts";
import { ipc } from "../lib/ipc";
import { advice } from "../lib/keyAdvice";
import { lookToday } from "../components/updates";
import { COMPUTER } from "../lib/platform";
import { attempt, choose, liveHosts, refresh, saveSettings, set, tidy, useStore } from "../lib/store";
import type { AuthMethod, Host, Key, Probe, Profile, Workspace } from "../lib/types";
import { PromptCard } from "../components/Connecting";
import { reasons, unwatch, watchKey } from "../lib/watch";
import { connectHost, openFiles, openStatus, tailOf } from "../terminal/sessions";
import { keyType } from "./Keys";

const SHAPE: Record<Status, CursorState> = { connected: "live", connecting: "busy", failed: "failed", idle: "idle", never: "idle" };

export function Hosts() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const probes = useStore((s) => s.probes);
  const picked = useStore((s) => s.chosen.hosts);
  const naming = useStore((s) => s.naming);
  const [f, setF] = useState<Filters>(NO_FILTERS);
  const [checking, setChecking] = useState(false);
  const [menu, setMenu] = useState<(MenuAt & { id: string }) | null>(null);
  const live = useMemo(() => liveHosts(tabs), [tabs]);
  const shown = useMemo(() => filterHosts(snap.hosts, f, snap.keys, snap.workspaces, live), [snap, f, live]);
  const filtering = !!(f.text || f.tags.length || f.auth || f.status);
  const best = useMemo(() => [...shown].sort((a, b) => rank(b.name, f.text) - rank(a.name, f.text) || byUse(a, b))[0], [shown, f.text]);
  const current = shown.find((h) => h.id === picked) ?? best;

  const change = (c: Partial<Filters>) => {
    setF((x) => ({ ...x, ...c }));
    set((s) => ({ chosen: { ...s.chosen, hosts: undefined } }));
  };
  const open = (id: string) => {
    leave(document.querySelector(`#name-${id} .name-word`));
    void connectHost(id);
  };

  const row = (h: Host): Name => {
    const p = defaultProfile(h);
    const status = statusOf(h, live);
    const { key, name, missing } = signIn(h, snap.keys);
    const probe = probes[h.id];
    const waits = tabs.some((t) => t.hostId === h.id && t.prompts.length > 0);
    return {
      id: h.id,
      name: h.name,
      cord: key?.cord,
      state: SHAPE[status],
      says: `${name}, ${STATUS_LABEL[status]}`,
      note: <span className={cx(missing && "bad")}>{name}</span>,
      more: waits ? <strong>Needs you</strong> : status === "failed" ? <span className="bad">Did not connect</span> : probe ? <Reach p={probe} behind={p.jumps.length > 0} /> : address(p),
    };
  };
  const groups = [
    ...snap.workspaces.map((w) => ({ w: w as Workspace | null, hosts: shown.filter((h) => h.workspaceId === w.id) })),
    { w: null, hosts: shown.filter((h) => !h.workspaceId) },
  ]
    .filter((g) => g.hosts.length || (g.w && !filtering))
    .map(({ w, hosts }) => ({
      id: w?.id ?? "none",
      says: w?.name ?? (snap.workspaces.length ? "No workspace" : "Hosts"),
      label: w && <MenuButton label={`Options for ${w.name}`} items={() => workspaceMenu(w)}>{w.name}</MenuButton>,
      names: [...hosts].sort(byUse).map(row),
      empty: "Empty. Move a host here from its menu.",
    }));

  const check = async () => {
    setChecking(true);
    const ids = shown.map((h) => h.id);
    set((s) => ({ probes: { ...s.probes, ...Object.fromEntries(ids.map((id) => [id, "checking" as const])) } }));
    const r = await attempt(ipc.call<Probe[]>("probe_hosts", { ids }));
    set((s) => {
      const next = { ...s.probes };
      for (const id of ids) delete next[id];
      if (r.ok) for (const p of r.value) next[p.hostId] = p;
      return { probes: next };
    });
    setChecking(false);
  };

  const toggle = <T,>(all: T[], x: T) => (all.includes(x) ? all.filter((y) => y !== x) : [...all, x]);
  const tags = allTags(snap.hosts);
  const filters = (): MenuItem[] => [
    ...(tags.length ? [{ heading: "Tag" }, ...tags.map((t): MenuItem => ({ label: t, checked: f.tags.includes(t), run: () => change({ tags: toggle(f.tags, t) }) })), "line" as const] : []),
    { heading: "Sign-in" },
    ...(Object.keys(AUTH_LABEL) as AuthMethod[]).map((a): MenuItem => ({ label: AUTH_LABEL[a], checked: f.auth === a, run: () => change({ auth: f.auth === a ? null : a }) })),
    "line",
    { heading: "Status" },
    ...(Object.keys(STATUS_LABEL) as Status[]).map((s): MenuItem => ({ label: STATUS_LABEL[s], checked: f.status === s, run: () => change({ status: f.status === s ? null : s }) })),
  ];
  const active = [...f.tags, f.auth && AUTH_LABEL[f.auth], f.status && STATUS_LABEL[f.status]].filter(Boolean).join(", ");

  return (
    <>
      <Page
        label="Hosts"
        groups={groups}
        rows={snap.hosts.length}
        every={snap.hosts.map((x) => x.name)}
        picked={picked === current?.id}
        chosen={current?.id}
        onChoose={(id) => choose("hosts", id)}
        onOpen={open}
        onMenu={(id, at) => setMenu({ ...at, id })}
        find={snap.hosts.length ? { value: f.text, set: (text) => change({ text }), placeholder: "Type to find a host" } : undefined}
        notices={<Notices />}
        panel={current && <Details key={current.id} h={current} status={statusOf(current, live)} onOpen={() => open(current.id)} />}
        empty={
          !snap.hosts.length ? (
            <div className="nothing">
              <h1>No hosts yet</h1>
              <p>Add a server by its address, or paste an ssh command you already use into the address field. Your keys stay on this {COMPUTER}.</p>
              <div className="row">
                <Button tone="primary" onClick={() => set({ sheet: { host: null } })}>New host</Button>
                {!snap.keys.length && <Button onClick={() => set({ view: "keys", keyDialog: "generate" })}>Generate a key</Button>}
              </div>
            </div>
          ) : !shown.length ? (
            <div className="nothing">
              <h1>No host matches</h1>
              <p>Try fewer letters, or clear the filter.</p>
              <div className="row"><Button onClick={() => setF(NO_FILTERS)}>Clear search and filter</Button></div>
            </div>
          ) : undefined
        }
        foot={
          <>
            {snap.hosts.length > 0 && (
              <>
                {filtering && <button type="button" onClick={() => setF(NO_FILTERS)}>Clear</button>}
                <MenuButton className={cx(active && "on")} label={active ? `Filter: ${active}` : "Filter"} items={filters}>{active || "Filter"}</MenuButton>
                <button type="button" disabled={checking} onClick={() => void check()}>{checking && <span className="spinner" aria-hidden />}Check reachability</button>
              </>
            )}
            <button type="button" className="strong" onClick={() => set({ sheet: { host: null } })}>New host</button>
          </>
        }
      />
      {menu && <Menu at={menu} items={hostMenu(snap.hosts.find((h) => h.id === menu.id)!)} label="Options" onClose={() => setMenu(null)} />}
      {naming && <WorkspaceName {...naming} onClose={() => set({ naming: null })} />}
    </>
  );
}

/** How a host is signed in to by default. */
function signIn(h: Host, keys: Key[]) {
  const p = defaultProfile(h);
  if (!isSsh(p)) return { key: undefined, missing: false, name: PROTOCOL_LABEL[p.protocol] };
  const key = p.auth === "key" ? keys.find((k) => k.id === p.keyId) : undefined;
  const missing = p.auth === "key" && (!key || (!key.hasPrivate && !key.inAgent));
  return { key, missing, name: p.auth !== "key" ? AUTH_LABEL[p.auth] : (key?.name ?? "No key chosen") };
}

function Reach({ p, behind }: { p: Probe | "checking"; behind: boolean }) {
  if (p === "checking") return <>Checking</>;
  if (p.reachable && p.millis === null) return <>Plugged in</>;
  if (p.message === "It is not plugged in.") return <span className="bad">Not plugged in</span>;
  if (behind) return <span title={p.message ?? undefined}>Behind a jump host</span>;
  return <span className={cx(!p.reachable && "bad")} title={p.message ?? undefined}>{p.reachable ? `Answers in ${p.millis || "under 1"} ms` : "No answer"}</span>;
}

const PARITY: Record<Profile["line"]["parity"], string> = { none: "no parity", even: "even parity", odd: "odd parity" };

function Details({ h, status, onOpen }: { h: Host; status: Status; onOpen: () => void }) {
  const { keys, hosts, history } = useStore((s) => s.snap)!;
  const probe = useStore((s) => s.probes[h.id]);
  const since = useStore((s) => s.tabs.find((t) => t.hostId === h.id && t.state === "connected")?.since);
  const watch = useStore((s) => s.watches[h.id]);
  const asking = useStore((s) => s.tasks[watchKey(h.id)]?.prompts[0]);
  const p = defaultProfile(h);
  const { key, name, missing } = signIn(h, keys);
  const on = status === "connected" || status === "connecting";
  const past = history.filter((e) => e.hostId === h.id && e.endedAt !== null).slice(0, 4);
  const failed = status === "failed" && h.lastResult;
  const ssh = isSsh(p);
  const serial = p.protocol === "serial";
  const guest = isFtp(p) && !p.username;
  return (
    <>
      <Acts>
        <Button tone="primary" onClick={onOpen}>{on ? "Show" : "Connect"}</Button>
        {ssh && <Button onClick={() => openFiles(h.id)}>Files</Button>}
        {ssh && <Button onClick={() => openStatus(h.id)}>Status</Button>}
        <MenuButton className="btn btn-plain" label={`More for ${h.name}`} right items={() => hostMenu(h)}>More</MenuButton>
      </Acts>
      {failed && (
        <div className="failure" role="status">
          <h3>{failed.message ?? "It did not connect"}</h3>
          <p>{ago(failed.at)}</p>
        </div>
      )}
      <Facts>
        {h.description && <Fact name="About">{h.description}</Fact>}
        {!ssh && <Fact name="Type">{name}{isOpen(p) ? <small>Nothing is encrypted</small> : isFtp(p) && <small>Encrypted with TLS</small>}</Fact>}
        <Fact name={serial ? "Port" : "Address"}>
          <Address>{serial ? portName(p.hostname) : address(p)}</Address>
          {p.jumps.length > 0 && <small>Through {list(p.jumps.map((j) => (j.kind === "host" ? (hosts.find((x) => x.id === j.hostId)?.name ?? "a deleted host") : j.hostname)))}</small>}
          {p.proxyCommand && <small>Through a proxy command</small>}
        </Fact>
        {serial && <Fact name="Speed">{p.line.speed}<small>{p.line.dataBits} data bits, {PARITY[p.line.parity]}, {plural(p.line.stopBits, "stop bit")}</small></Fact>}
        {p.lastAddress && p.lastAddress !== p.hostname && <Fact name="IP"><code>{p.lastAddress}</code></Fact>}
        {ssh && <Fact name={p.auth === "key" ? "Key" : "Sign-in"}>
          <MenuButton className={cx("fact-btn", missing && "bad")} label={`Sign-in for ${h.name}`} items={() => keyMenu(h)}>
            {name} <Icon name="down" size={13} />
          </MenuButton>
          {key && <small>{keyType(key)}, {tidy(key.privatePath ?? key.publicPath) || "in the SSH agent"}</small>}
          {missing && key && <small className="bad">The private key is not on this {COMPUTER}.</small>}
        </Fact>}
        <Fact name="Password">
          {guest ? "Not needed, signs in as a guest" : p.hasSavedPassword ? <Secret what={{ of: "login", hostId: h.id, profileId: p.id }} name={`password of ${h.name}`} /> : <Add h={h} />}
        </Fact>
        {ssh && <Fact name="Sudo">
          {p.hasSavedSudo ? <Secret what={{ of: "sudo", hostId: h.id, profileId: p.id }} name={`sudo password of ${h.name}`} /> : p.hasSavedPassword ? "Same password" : <Add h={h} />}
        </Fact>}
        {h.profiles.length > 1 && (
          <Fact name="Profile">
            <MenuButton className="fact-btn" label={`Profiles of ${h.name}`} items={() => h.profiles.map((x): MenuItem => ({ label: x.name, note: address(x), run: () => void connectHost(h.id, { profileId: x.id }) }))}>
              {p.name} <Icon name="down" size={13} />
            </MenuButton>
            <small>{plural(h.profiles.length - 1, "other profile")}</small>
          </Fact>
        )}
        <Fact name="Last used">{since ? <Since at={since} /> : ago(h.lastConnectedAt)}</Fact>
        {probe && <Fact name="Reachable"><Reach p={probe} behind={p.jumps.length > 0} /></Fact>}
        {watch && <Fact name="Watching for"><span className="watching">{list(reasons(watch))}</span> <span className="secret-acts"><button type="button" className="link" onClick={() => unwatch(h.id)}>Stop</button></span></Fact>}
        {h.tags.length > 0 && <Fact name="Tags">{h.tags.join(", ")}</Fact>}
        {h.notes && <Fact name="Notes"><span className="server-text">{h.notes}</span></Fact>}
      </Facts>
      {asking && <PromptCard key={asking.id} id={asking.id} q={asking.question} keys={keys} />}
      {ssh && <Databases h={h} />}
      {status === "connected" && <Peek hostId={h.id} name={h.name} onOpen={onOpen} />}
      {past.length > 0 && (
        <section>
          <h2>Recent sessions</h2>
          <ul className="recent">
            {past.map((e) => (
              <li key={e.id}>
                <span>{ago(e.startedAt)}</span>
                <span className={cx(!e.ok && "bad")} title={e.message ?? undefined}>{e.openedIn ? `In ${e.openedIn}` : !e.ok ? (e.message ?? "Failed") : duration(e.endedAt! - e.startedAt)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

const Add = ({ h }: { h: Host }) => <button type="button" className="fact-btn" onClick={() => set({ sheet: { host: h, passwords: true } })}>Not saved</button>;

function Since({ at }: { at: number }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  return <>Now, for {duration(Date.now() - at)}</>;
}

/** The last lines of the terminal that is open there, as they arrive. */
function Peek({ hostId, name, onOpen }: { hostId: string; name: string; onOpen: () => void }) {
  const [text, setText] = useState(() => tailOf(hostId));
  useEffect(() => {
    let timer = 0;
    const look = () => (timer ||= window.setTimeout(() => {
      timer = 0;
      setText(tailOf(hostId));
    }, 90));
    const heard = (e: Event) => (e as CustomEvent).detail === hostId && look();
    addEventListener("patchbay:traffic", heard);
    look();
    return () => {
      clearTimeout(timer);
      removeEventListener("patchbay:traffic", heard);
    };
  }, [hostId]);
  if (!text) return null;
  return <button type="button" className="peek" aria-label={`Show the terminal on ${name}`} onClick={onOpen}><pre>{text}</pre></button>;
}

const workspaceMenu = (w: Workspace): MenuItem[] => [
  { label: "Rename\u2026", icon: "edit", run: () => set({ naming: { w } }) },
  {
    label: "Delete workspace\u2026", icon: "trash", danger: true,
    run: () =>
      ask({
        title: `Delete the workspace ${w.name}?`,
        body: <p>Its hosts are kept and moved out of the workspace.</p>,
        action: "Delete workspace",
        danger: true,
        run: async () => {
          if ((await attempt(ipc.call("delete_workspace", { id: w.id }))).ok) await refresh();
        },
      }),
  },
];

/** A name for a workspace, and the host that goes into a new one. */
function WorkspaceName({ w, hostId, onClose }: { w?: Workspace; hostId?: string; onClose: () => void }) {
  const [name, setName] = useState(w?.name ?? "");
  const save = async () => {
    const r = await attempt(ipc.call<Workspace>("save_workspace", { id: w?.id ?? "", name }));
    if (!r.ok) return;
    if (hostId) await attempt(ipc.call("patch_host", { id: hostId, workspaceId: r.value.id }));
    await refresh();
    onClose();
  };
  return (
    <Dialog
      title={w ? "Rename workspace" : "New workspace"}
      onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" disabled={!name.trim()} onClick={save}>{w ? "Rename" : "Create"}</Button></>}
    >
      <form onSubmit={(e) => { e.preventDefault(); void save(); }}>
        <input className="input" autoFocus value={name} maxLength={60} placeholder="Research, Personal, Client work" aria-label="Workspace name" onChange={(e) => setName(e.target.value)} />
      </form>
    </Dialog>
  );
}

/** What deserves a look, in one line each. */
function Notices() {
  const welcome = useStore((s) => s.welcome);
  const config = useStore((s) => s.config);
  const { keys: all, hosts, settings } = useStore((s) => s.snap)!;
  const keys = all.filter((k) => !k.hidden);
  const fresh = settings.watchSshConfig ? (config?.items.filter((i) => i.state === "new" || i.state === "changed") ?? []) : [];
  const open = keys.filter((k) => k.tooOpen);
  const weak = keys.filter((k) => advice(k)?.weak && hostsUsing(k.id, hosts).length);
  // One question at a time, and never the first thing someone reads.
  const askUpdates = settings.updates === "ask" && hosts.length > 0 && !welcome && !fresh.length && !open.length && !weak.length;
  if (!welcome && !fresh.length && !open.length && !weak.length && !askUpdates) return null;
  const answer = (updates: "on" | "off") => {
    saveSettings((s) => ({ ...s, updates }));
    void lookToday();
  };
  return (
    <div className="notices">
      {welcome && (
        <div className="notice">
          <p>Found {plural(welcome.keys, "key")} on this computer and brought in {plural(welcome.hosts, "host")} from ~/.ssh/config. Nothing in your .ssh folder was changed.</p>
          <button type="button" className="link" onClick={() => set({ welcome: null })}>Dismiss</button>
        </div>
      )}
      {fresh.length > 0 && (
        <div className="notice">
          <p>{plural(fresh.length, "entry", "entries")} in ~/.ssh/config {fresh.length === 1 ? "is" : "are"} new or changed.</p>
          <button type="button" className="link" onClick={() => choose("settings", "config")}>Review</button>
        </div>
      )}
      {open.length > 0 && (
        <div className="notice notice-warn">
          <Icon name="warn" />
          <p>{open.length === 1 ? `The private key ${open[0].name} can be read by other accounts on this computer.` : `${open.length} private keys can be read by other accounts on this computer.`}</p>
          <button type="button" className="link" onClick={() => choose("keys", open[0].id)}>Fix</button>
        </div>
      )}
      {weak.map((k) => (
        <div key={k.id} className="notice notice-warn">
          <Icon name="warn" />
          <p>{k.name}: {advice(k)!.long}</p>
          <button type="button" className="link" onClick={() => set({ replacing: k.id })}>Replace</button>
        </div>
      ))}
      {askUpdates && (
        <div className="notice">
          <p>Tell you when a new version of Patchbay is out? It asks GitHub once a day and sends nothing about you.</p>
          <button type="button" className="link" onClick={() => answer("on")}>Yes, tell me</button>
          <button type="button" className="link" onClick={() => answer("off")}>No</button>
        </div>
      )}
    </div>
  );
}
