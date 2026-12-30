import { useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../components/Icon";
import { Jack } from "../components/Jack";
import { hostMenu, keyMenu, patchHost } from "../components/hostMenu";
import { ask } from "../components/Overlays";
import { Button, Dialog, IconButton, Menu, type MenuAt, MenuButton, type MenuItem, cx } from "../components/ui";
import { ago, list, plural } from "../lib/format";
import { AUTH_LABEL, type Filters, NO_FILTERS, STATUS_LABEL, type Status, address, allTags, byUse, defaultProfile, filterHosts, statusOf } from "../lib/hosts";
import { ipc } from "../lib/ipc";
import { attempt, liveHosts, refresh, set, useStore } from "../lib/store";
import type { AuthMethod, Host, Probe, Workspace } from "../lib/types";
import { connectHost } from "../terminal/sessions";

export function Hosts() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const [f, setF] = useState<Filters>(NO_FILTERS);
  const [naming, setNaming] = useState<Workspace | "new" | null>(null);
  const [checking, setChecking] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const live = useMemo(() => liveHosts(tabs), [tabs]);
  const tags = useMemo(() => allTags(snap.hosts), [snap.hosts]);
  const shown = useMemo(() => filterHosts(snap.hosts, f, snap.keys, snap.workspaces, live), [snap, f, live]);
  const filtering = f.text || f.tags.length || f.auth || f.status;

  useEffect(() => {
    const find = (e: KeyboardEvent) => {
      if (((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") || (e.key === "/" && !(e.target as HTMLElement).closest("input, textarea, select, dialog"))) {
        e.preventDefault();
        search.current?.focus();
        search.current?.select();
      }
    };
    addEventListener("keydown", find);
    return () => removeEventListener("keydown", find);
  }, []);

  const groups = [
    ...snap.workspaces.map((w) => ({ w: w as Workspace | null, hosts: shown.filter((h) => h.workspaceId === w.id) })),
    { w: null, hosts: shown.filter((h) => !h.workspaceId) },
  ].filter((g) => g.hosts.length || (g.w && !filtering));

  const check = async () => {
    setChecking(true);
    const ids = shown.map((h) => h.id);
    set((s) => ({ probes: { ...s.probes, ...Object.fromEntries(ids.map((id) => [id, "checking" as const])) } }));
    const r = await attempt(ipc.call<Probe[]>("probe_hosts", { ids }));
    set((s) => {
      const probes = { ...s.probes };
      for (const id of ids) delete probes[id];
      if (r.ok) for (const p of r.value) probes[p.hostId] = p;
      return { probes };
    });
    setChecking(false);
  };

  return (
    <div className="page">
      <header className="page-head" data-tauri-drag-region="deep">
        <h1>Hosts</h1>
        <div className="row">
          <Button icon="folderPlus" onClick={() => setNaming("new")}>New workspace</Button>
          <Button tone="primary" icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
        </div>
      </header>
      {snap.hosts.length > 0 && (
        <div className="toolbar">
          <div className="search">
            <Icon name="search" />
            <input
              ref={search}
              type="search"
              placeholder="Search hosts, tags and notes"
              aria-label="Search hosts"
              value={f.text}
              onChange={(e) => setF({ ...f, text: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === "Enter" && shown[0]) void connectHost(shown[0].id);
                if (e.key === "Escape") setF({ ...f, text: "" });
              }}
            />
          </div>
          <Filter label="Tag" value={f.tags.join(", ")} disabled={!tags.length} items={tags.map((t) => ({ label: t, checked: f.tags.includes(t), run: () => setF({ ...f, tags: f.tags.includes(t) ? f.tags.filter((x) => x !== t) : [...f.tags, t] }) }))} />
          <Filter label="Sign-in" value={f.auth && AUTH_LABEL[f.auth]} items={(Object.keys(AUTH_LABEL) as AuthMethod[]).map((a) => ({ label: AUTH_LABEL[a], checked: f.auth === a, run: () => setF({ ...f, auth: f.auth === a ? null : a }) }))} />
          <Filter label="Status" value={f.status && STATUS_LABEL[f.status]} items={(Object.keys(STATUS_LABEL) as Status[]).map((s) => ({ label: STATUS_LABEL[s], checked: f.status === s, run: () => setF({ ...f, status: f.status === s ? null : s }) }))} />
          {filtering ? <button type="button" className="link" onClick={() => setF(NO_FILTERS)}>Clear</button> : null}
          <span className="grow" />
          <Button tone="ghost" icon="probe" busy={checking} onClick={check}>Check reachability</Button>
        </div>
      )}

      {!snap.hosts.length ? (
        <div className="empty">
          <h2>No hosts yet</h2>
          <p>Add a server by its address, or paste an ssh command you already use into the address field.</p>
          <Button tone="primary" icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
        </div>
      ) : !shown.length ? (
        <div className="empty">
          <h2>No host matches</h2>
          <p>Try fewer words, or clear the filters.</p>
          <Button onClick={() => setF(NO_FILTERS)}>Clear search and filters</Button>
        </div>
      ) : (
        groups.map((g) => (
          <section key={g.w?.id ?? "none"} className="group">
            {(snap.workspaces.length > 0) && (
              <header>
                <h2>{g.w?.name ?? "No workspace"}</h2>
                <span className="muted">{g.hosts.length}</span>
                {g.w && (
                  <MenuButton
                    className="icon-btn"
                    label={`Options for ${g.w.name}`}
                    items={() => [
                      { label: "Rename\u2026", icon: "edit", run: () => setNaming(g.w) },
                      {
                        label: "Delete workspace\u2026", icon: "trash", danger: true,
                        run: () =>
                          ask({
                            title: `Delete the workspace ${g.w!.name}?`,
                            body: <p>Its hosts are kept and moved out of the workspace.</p>,
                            action: "Delete workspace",
                            danger: true,
                            run: async () => {
                              if ((await attempt(ipc.call("delete_workspace", { id: g.w!.id }))).ok) await refresh();
                            },
                          }),
                      },
                    ]}
                  />
                )}
              </header>
            )}
            {g.hosts.length ? (
              <ul className="hosts">{[...g.hosts].sort(byUse).map((h) => <Row key={h.id} h={h} status={statusOf(h, live)} />)}</ul>
            ) : (
              <p className="muted group-empty">Empty. Move a host here from its menu.</p>
            )}
          </section>
        ))
      )}
      {naming && <WorkspaceName w={naming === "new" ? null : naming} onClose={() => setNaming(null)} />}
    </div>
  );
}

function Filter({ label, value, items, disabled }: { label: string; value: string | null; items: MenuItem[]; disabled?: boolean }) {
  return (
    <MenuButton className={cx("filter", value && "on")} label={value ? `${label}: ${value}` : `Filter by ${label.toLowerCase()}`} items={() => items} disabled={disabled}>
      {value ? <><span className="muted">{label}</span> {value}</> : label}
      <Icon name="down" size={13} />
    </MenuButton>
  );
}

function Reach({ id, behind }: { id: string; behind: boolean }) {
  const p = useStore((s) => s.probes[id]);
  if (!p) return null;
  if (p === "checking") return <span className="reach">Checking</span>;
  if (behind) return <span className="reach" title={p.message ?? undefined}>Behind a jump host</span>;
  return (
    <span className={cx("reach", !p.reachable && "warn")} title={p.message ?? undefined}>
      {p.reachable ? `Answers in ${p.millis || "under 1"} ms` : "No answer"}
    </span>
  );
}

function Row({ h, status }: { h: Host; status: Status }) {
  const { keys, hosts } = useStore((s) => s.snap)!;
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const p = defaultProfile(h);
  const key = p.auth === "key" ? keys.find((k) => k.id === p.keyId) : undefined;
  const missing = key && !key.hasPrivate && !key.inAgent;
  const on = status === "connected" || status === "connecting";
  return (
    <li
      className={`host is-${status}`}
      onContextMenu={(e) => {
        e.preventDefault();
        setMenu({ x: e.clientX, y: e.clientY });
      }}
    >
      <button type="button" className="host-open" onClick={() => void connectHost(h.id)} aria-label={`${on ? "Show" : "Connect to"} ${h.name}`}>
        <Jack cord={key?.cord} state={status === "connected" ? "live" : status === "connecting" ? "busy" : status === "failed" ? "failed" : "idle"} />
        <span className="host-name">
          <strong>{h.name}</strong>
          {h.description && <small>{h.description}</small>}
        </span>
        <span className="host-address">
          <code>{address(p)}</code>
          {p.jumps.length > 0 && <small>Through {list(p.jumps.map((j) => (j.kind === "host" ? (hosts.find((x) => x.id === j.hostId)?.name ?? "a deleted host") : j.hostname)))}</small>}
          {h.profiles.length > 1 && <small>{p.name}, {plural(h.profiles.length - 1, "other profile")}</small>}
        </span>
        <span className="host-last" title={h.lastResult?.message ?? undefined}>
          {status === "connected" ? "Connected" : status === "connecting" ? "Connecting" : status === "failed" ? <span className="bad">Failed {ago(h.lastResult!.at).replace(/^(Just|Yesterday)/, (w) => w.toLowerCase())}</span> : ago(h.lastConnectedAt)}
          <Reach id={h.id} behind={p.jumps.length > 0} />
        </span>
        <span className="host-go">{on ? "Show" : "Connect"}</span>
      </button>
      <span className="host-key">
        <MenuButton className={cx("key-chip", missing && "warn")} label={`Sign-in for ${h.name}`} items={() => keyMenu(h)}>
          {missing && <Icon name="warn" size={13} />}
          {p.auth === "key" ? (key?.name ?? "No key") : AUTH_LABEL[p.auth]}
          <Icon name="down" size={12} />
        </MenuButton>
      </span>
      <span className="host-tags">{h.tags.map((t) => <span key={t} className="tag">{t}</span>)}</span>
      <span className="host-tools">
        <IconButton icon="pin" label={h.pinned ? `Unpin ${h.name}` : `Pin ${h.name}`} className={cx(h.pinned && "on")} aria-pressed={h.pinned} onClick={() => void patchHost(h.id, { pinned: !h.pinned })} />
        <IconButton icon="edit" label={`Edit ${h.name}`} onClick={() => set({ sheet: { host: h } })} />
        <MenuButton className="icon-btn" label={`More for ${h.name}`} right items={() => hostMenu(h)} />
      </span>
      {menu && <Menu at={menu} items={hostMenu(h)} label={`Options for ${h.name}`} onClose={() => setMenu(null)} />}
    </li>
  );
}

function WorkspaceName({ w, onClose }: { w: Workspace | null; onClose: () => void }) {
  const [name, setName] = useState(w?.name ?? "");
  const save = async () => {
    if ((await attempt(ipc.call("save_workspace", { id: w?.id ?? "", name }))).ok) {
      await refresh();
      onClose();
    }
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
