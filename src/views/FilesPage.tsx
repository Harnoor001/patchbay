import { useEffect, useMemo, useState } from "react";
import { Cursor } from "../components/Cursor";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Button, Dialog, Field, Menu, type MenuAt, type MenuItem, cx } from "../components/ui";
import { across, baseName, inPlace, placeName } from "../lib/copies";
import { list as sentence, plural } from "../lib/format";
import { byUse, defaultProfile, hasFiles, isOpen, isSsh, rank } from "../lib/hosts";
import { ipc } from "../lib/ipc";
import { HERE, VAULT } from "../lib/platform";
import { type SideName, attempt, get, refresh, set, useStore } from "../lib/store";
import type { Snapshot, Via } from "../lib/types";
import { isCopying, onSide, seeAs, setSide } from "../terminal/sessions";
import { Files, Transfers } from "./Files";
import { Link, look, shape } from "./Sessions";

const cordOf = (snap: Snapshot, hostId: string) => {
  const h = snap.hosts.find((x) => x.id === hostId);
  const p = h && defaultProfile(h);
  return snap.keys.find((k) => p?.auth === "key" && k.id === p.keyId)?.cord;
};

/** Changing a side would cut off a copy, so that is asked first. */
function change(side: SideName, to: Parameters<typeof setSide>[1]) {
  const go = () => setSide(side, to);
  if (!(["left", "right"] as const).some((x) => { const t = onSide(x); return t && isCopying(t.id); })) return go();
  ask({ title: "Stop copying?", body: <p>Files are still being copied. What has not arrived yet will be left out.</p>, action: "Stop and change", run: go });
}

/** Two lists of files next to each other. Whatever is dragged across is copied. */
export function FilesPage({ visible }: { visible: boolean }) {
  const left = useStore((s) => onSide("left", s.tabs));
  const right = useStore((s) => onSide("right", s.tabs));
  const [mine, setMine] = useState<SideName>("left");
  const [begun, setBegun] = useState(false);

  // The first time, one side is this computer. After that the page is as it was left.
  useEffect(() => {
    if (!visible || begun) return;
    setBegun(true);
    if (!onSide("left") && !onSide("right")) setSide("left", {});
  }, [visible, begun]);

  const both = left?.state === "connected" && right?.state === "connected";
  return (
    <div className="copying" hidden={!visible}>
      <div className="sides">
        <Side side="left" on={visible} mine={mine === "left"} onMine={setMine} />
        <Side side="right" on={visible} mine={mine === "right"} onMine={setMine} />
      </div>
      <Transfers brief tabs={[left, right].filter((t) => !!t)} />
      <footer className="foot">
        <span>{both ? "Drag files across to copy them. The original always stays where it is." : "Choose a place on each side, then drag files across to copy them."}</span>
      </footer>
    </div>
  );
}

function Side({ side, on, mine, onMine }: { side: SideName; on: boolean; mine: boolean; onMine: (s: SideName) => void }) {
  const snap = useStore((s) => s.snap)!;
  const tab = useStore((s) => onSide(side, s.tabs));
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const word = side === "left" ? "left" : "right";
  if (!tab) {
    return (
      <section className="side" aria-label={`Nothing on the ${word} yet`}>
        {on && <Places side={side} />}
      </section>
    );
  }
  const { host, key, place, profile } = look(tab, snap);
  const as = tab.pane.kind === "files" ? tab.pane.as : undefined;
  return (
    <section className="side" aria-label={`${placeName(tab, snap)}, on the ${word}`} onPointerDownCapture={() => onMine(side)} onFocusCapture={() => onMine(side)}>
      <h2 className="side-head">
        <button
          type="button"
          aria-haspopup="menu"
          aria-expanded={!!menu}
          aria-label={`${placeName(tab, snap)}. Show another place on the ${word}`}
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            setMenu(menu ? null : { x: r.left, y: r.bottom + 4 });
          }}
        >
          <span className="name-word">{place}{as && ` as ${as.user}`}</span>
          <Cursor cord={key?.cord} state={shape(tab)} />
          <Icon name="down" size={15} />
        </button>
        {host && host.profiles.length > 1 && <small>{profile?.name}</small>}
        {isOpen(profile) && <small>Not encrypted</small>}
      </h2>
      <div className="side-body">
        <Files key={tab.id} tab={tab} on={on} mine={mine} />
        <Link tab={tab} mine={mine} />
      </div>
      {menu && <Menu at={menu} label={`Places for the ${word}`} items={placeItems(side, snap)} onClose={() => setMenu(null)} />}
    </section>
  );
}

function placeItems(side: SideName, snap: Snapshot): MenuItem[] {
  const tab = onSide(side);
  const host = snap.hosts.find((h) => h.id === tab?.hostId);
  const profile = host?.profiles.find((p) => p.id === tab?.profileId);
  const as = tab?.pane.kind === "files" ? tab.pane.as : undefined;
  const users: MenuItem[] = !tab || !host || !isSsh(profile) || !profile ? [] : [
    { heading: `Files on ${host.name}` },
    { label: profile.username, icon: "hosts", checked: !as, run: () => as && change(side, { hostId: host.id, profileId: profile.id }) },
    ...(profile.users ?? []).map((u): MenuItem => ({ label: `as ${u.name}`, icon: "hosts", checked: as?.user === u.name, run: () => change(side, { hostId: host.id, profileId: profile.id, as: { user: u.name, via: u.via } }) })),
    { label: "As another user\u2026", icon: "key", run: () => set({ switching: tab.id }) },
    "line",
  ];
  return [
    ...users,
    { heading: "Show here" },
    { label: HERE, icon: "laptop", checked: !!tab && !tab.hostId, run: () => (tab && !tab.hostId ? undefined : change(side, {})) },
    ...[...snap.hosts].sort(byUse).flatMap((h) => h.profiles.filter(hasFiles).map((p): MenuItem => ({
      label: h.profiles.length > 1 ? `${h.name}, ${p.name}` : h.name,
      mark: <Cursor cord={p.auth === "key" ? snap.keys.find((k) => k.id === p.keyId)?.cord : null} />,
      run: () => change(side, { hostId: h.id, profileId: p.id }),
    }))),
    ...(tab ? ["line", { label: tab.hostId ? "Disconnect" : "Put away", icon: "close", run: () => change(side, null) }] as MenuItem[] : []),
  ];
}

/** What an empty side can show: this computer and every host, by name. */
function Places({ side }: { side: SideName }) {
  const snap = useStore((s) => s.snap)!;
  const there = useStore((s) => onSide(side === "left" ? "right" : "left", s.tabs));
  const [text, setText] = useState("");
  const all = useMemo(() => {
    const hosts = snap.hosts.filter((h) => hasFiles(defaultProfile(h))).sort(byUse).map((h) => ({ id: h.id, name: h.name, cord: cordOf(snap, h.id) as number | null | undefined }));
    return [...(there && !there.hostId ? [] : [{ id: "", name: HERE, cord: null }]), ...hosts];
  }, [snap, there]);
  const shown = text.trim() ? all.filter((p) => rank(p.name, text.trim()) > 0) : all;
  const open = (id: string) => setSide(side, id ? { hostId: id, profileId: snap.hosts.find((h) => h.id === id)!.defaultProfileId } : {});
  return (
    <div className="places">
      <h2>{side === "right" && there && !there.hostId ? "Which server?" : "What to show here?"}</h2>
      {all.length > 9 && <input className="input" aria-label="Find a host" placeholder="Type to find" value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => e.key === "Enter" && shown[0] && open(shown[0].id)} />}
      <ul>
        {shown.map((p) => (
          <li key={p.id}>
            <button type="button" onClick={() => open(p.id)}><span className="name-word">{p.name}</span><Cursor cord={p.cord} /></button>
          </li>
        ))}
      </ul>
      {!shown.length && <p className="muted">No host is called that.</p>}
      {!snap.hosts.length && <Button onClick={() => set({ sheet: { host: null } })}>Add a host</Button>}
    </div>
  );
}

// ---- over everything -------------------------------------------------------------------------------

export function CopyOverlays() {
  const switching = useStore((s) => s.switching);
  return (
    <>
      <Carried />
      <Clash />
      {switching && <AsUser key={switching} id={switching} />}
    </>
  );
}

/** What is being dragged, and what will happen when it is let go. */
function Carried() {
  const c = useStore((s) => s.carrying);
  const over = useStore((s) => s.over);
  const to = useStore((s) => s.tabs.find((t) => t.id === s.over?.tabId));
  const other = useStore((s) => { const from = s.tabs.find((t) => t.id === s.carrying?.from); return from && across(from, s); });
  if (!c) return null;
  const place = to && inPlace(placeName(to));
  const says = to?.path ? `Copy to ${over?.folder ?? baseName(to.path)} on ${place}` : !c.from ? "Let go over the files of a server" : other ? `Drop it on ${inPlace(placeName(other))}` : "Open the Files page to copy to another place";
  return (
    <div className={cx("carried", !!to && "carried-yes")} style={{ transform: `translate(${Math.min(c.x + 14, innerWidth - 300)}px, ${Math.min(c.y + 12, innerHeight - 60)}px)` }} role="status">
      {c.from && <strong>{c.names.length === 1 ? c.names[0] : plural(c.names.length, "item")}</strong>}
      <span>{says}</span>
    </div>
  );
}

function Clash() {
  const clash = useStore((s) => s.clash);
  if (!clash) return null;
  const { names, folder, go } = clash;
  const many = names.length > 1;
  const close = () => set({ clash: null });
  const answer = (how: Parameters<typeof go>[0]) => (close(), go(how));
  return (
    <Dialog
      title={many ? `${names.length} of these are already in ${folder}` : `${names[0]} is already in ${folder}`}
      onClose={close}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <span className="grow" />
          <Button tone="danger" onClick={() => answer("replace")}>Replace</Button>
          <Button onClick={() => answer("skip")}>Skip</Button>
          <Button tone="primary" onClick={() => answer("keepBoth")}>Keep both</Button>
        </>
      }
    >
      <div className="prose">
        {many && <p>{sentence(names.slice(0, 6))}{names.length > 6 && ` and ${names.length - 6} more`}.</p>}
        <p>Keep both adds a number to the new {many ? "names" : "name"}. Skip copies only what is missing. Replace cannot be undone. In a folder, only files with the same name are replaced.</p>
      </div>
    </Dialog>
  );
}

function AsUser({ id }: { id: string }) {
  const tab = get().tabs.find((t) => t.id === id);
  const snap = useStore((s) => s.snap)!;
  const host = snap.hosts.find((h) => h.id === tab?.hostId);
  const profile = host?.profiles.find((p) => p.id === tab?.profileId);
  const [user, setUser] = useState("root");
  const [via, setVia] = useState<Via>("su");
  const close = () => set({ switching: null });
  if (!tab || !host || !profile) return null;
  const known = profile.users ?? [];
  const name = user.trim();
  const wrong = /[\s\p{Cc}]/u.test(name) || name.startsWith("-");
  const open = () => {
    if (!name || wrong) return;
    close();
    seeAs(id, { user: name, via });
  };
  const forget = async (u: string) => {
    await attempt(ipc.call("forget_user", { hostId: host.id, profileId: profile.id, user: u }));
    await refresh();
  };
  return (
    <Dialog
      title="See files as another user"
      onClose={close}
      footer={<><Button onClick={close}>Cancel</Button><span className="grow" /><Button tone="primary" disabled={!name || wrong} onClick={open}>Open files</Button></>}
    >
      <form className="as-user" onSubmit={(e) => { e.preventDefault(); open(); }}>
        <Field label={`User on ${host.name}`} error={wrong ? "A user name has no spaces, and does not begin with a dash." : null}>
          {(fid, by) => <input id={fid} className="input" aria-describedby={by} value={user} spellCheck={false} autoCapitalize="off" autoCorrect="off" onFocus={(e) => e.target.select()} onChange={(e) => setUser(e.target.value)} />}
        </Field>
        <div className="choices" role="radiogroup" aria-label="How to become that user">
          <label>
            <input type="radio" name="via" checked={via === "su"} onChange={() => setVia("su")} />
            <span><strong>I know the password of {name || "that user"}</strong><small>Uses su. The password can be saved in {VAULT === "Keychain" ? "your Keychain" : VAULT}.</small></span>
          </label>
          <label>
            <input type="radio" name="via" checked={via === "sudo"} onChange={() => setVia("sudo")} />
            <span><strong>{profile.username} may use sudo</strong><small>Uses your own password on this server{profile.hasSavedPassword ? ", which is saved" : ""}.</small></span>
          </label>
        </div>
        {known.length > 0 && (
          <ul className="as-known">
            {known.map((u) => (
              <li key={u.name}><span>{u.name}<small>{u.hasSavedPassword ? "Password saved" : `With ${u.via}`}</small></span><Button small type="button" onClick={() => void forget(u.name)}>Forget<span className="unseen"> {u.name}</span></Button></li>
            ))}
          </ul>
        )}
      </form>
    </Dialog>
  );
}
