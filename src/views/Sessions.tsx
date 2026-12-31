import { type CSSProperties, type PointerEvent, useEffect, useMemo, useRef, useState } from "react";
import { PromptCard, Route, stageSays } from "../components/Connecting";
import { Icon } from "../components/Icon";
import { Cursor, type CursorState } from "../components/Cursor";
import { ask } from "../components/Overlays";
import { PasswordOffer } from "../components/PasswordOffer";
import { Button, IconButton, Menu, type MenuAt, MenuButton, type MenuItem, cx, useSize } from "../components/ui";
import { duration, list, plural } from "../lib/format";
import { address, byUse, defaultProfile, isSsh, lineCode } from "../lib/hosts";
import { type Divider, panes, place } from "../lib/layout";
import { COMPUTER, HERE, keyHint } from "../lib/platform";
import { type Group, type Tab, get, set, useStore } from "../lib/store";
import { permit } from "../lib/tell";
import type { Host, Snapshot } from "../lib/types";
import {
  closeTab, connectHost, eachSession, focusPane, isTerminal, link, openLocal, profileOf, resizePanes, sendBreak, session, showTab, sideOf, splitPane, terminalTheme, togglePane, typeInAll,
} from "../terminal/sessions";
import { terminalColours } from "../terminal/themes";
import { Files } from "./Files";
import { Server } from "./Server";

export function look(t: Tab, snap: Snapshot) {
  const host = snap.hosts.find((h) => h.id === t.hostId);
  const profile = host?.profiles.find((p) => p.id === t.profileId) ?? (host && defaultProfile(host));
  const keyId = t.keyId ?? (profile?.auth === "key" ? profile.keyId : null);
  const place = t.hostId ? (host?.name ?? "Deleted host") : HERE;
  return { host, profile, key: snap.keys.find((k) => k.id === keyId), place };
}

/** What a pane shows, when that is not simply a shell on the host. */
function paneNote(t: Tab): string {
  if (t.pane.kind === "files") return t.pane.as ? `Files as ${t.pane.as.user}` : "Files";
  if (t.pane.kind === "server") return "Server";
  if (t.pane.kind === "database") return t.pane.name;
  if (t.pane.kind === "container") return t.pane.logs ? `Log of ${t.pane.name}` : t.pane.name;
  return "";
}

export const shape = (t: Tab): CursorState => (t.state === "connected" ? "live" : t.state === "connecting" || t.again ? "busy" : t.error ? "failed" : "idle");

/** Closing a live terminal ends whatever is running in it, so that is confirmed first. */
export function requestClose(ids: string[]) {
  const { tabs, snap } = get();
  if (!snap) return;
  const all = tabs.filter((t) => ids.includes(t.id));
  const close = () => all.forEach((t) => closeTab(t.id));
  const busy = all.filter((t) => t.state === "connected" && isTerminal(t) && !(t.pane.kind === "container" && t.pane.logs));
  const moving = all.some((t) => get().transfers[t.id]?.some((x) => x.state === "running" || x.state === "counting"));
  if (moving) {
    return ask({ title: "Stop copying?", body: <p>Files are still being copied. What has not arrived yet will be left out.</p>, action: "Stop and close", run: close });
  }
  if (!busy.length || !snap.settings.confirmClose) return close();
  const names = [...new Set(busy.map((t) => look(t, snap).place))];
  const kept = busy.every((t) => look(t, snap).profile?.advanced.tmux && t.pane.kind === "shell");
  ask({
    title: names[0] === HERE && names.length === 1 ? "Close this terminal?" : `Disconnect from ${list(names)}?`,
    body: kept ? <p>Programs keep running in tmux on the server, and are there again next time.</p> : <p>Programs running in {busy.length === 1 ? "this terminal" : `these ${busy.length} terminals`} will stop, unless they run inside tmux or screen.</p>,
    action: names[0] === HERE ? "Close" : "Disconnect",
    run: close,
  });
}

/** The open sessions, in the bar at the top of the window. */
export function Tabs() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const groups = useStore((s) => s.groups);
  const here = useStore((s) => s.view === "sessions");
  const active = useStore((s) => s.tabs.find((t) => t.id === s.activeTab)?.group);
  return (
    <div className="tabs">
      {groups.length > 0 && (
        <div role="tablist" aria-label="Open sessions">
          {groups.map((g) => <GroupTab key={g.id} g={g} tabs={tabs} snap={snap} on={here && g.id === active} />)}
        </div>
      )}
      <MenuButton className="icon-btn" label="Open another session" right items={() => newItems(snap)}>
        <Icon name="plus" size={17} />
      </MenuButton>
    </div>
  );
}

export function Sessions({ visible }: { visible: boolean }) {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const groups = useStore((s) => s.groups);
  const active = useStore((s) => s.activeTab);
  const current = tabs.find((t) => t.id === active);
  const group = groups.find((g) => g.id === current?.group);
  const stage = useRef<HTMLDivElement>(null);

  // New font, colours or theme: every open terminal follows at once.
  const appLook = useStore((s) => s.look);
  const { terminal } = snap.settings;
  useEffect(() => {
    eachSession((s) => s.apply(terminal));
  }, [terminal, appLook, snap.keys]);

  const placed = group && place(group.layout);
  return (
    <div className="sessions" hidden={!visible}>
      <div ref={stage} className="stage" style={{ "--term-bg": terminalColours(terminal.palette, terminalTheme(terminal)).background } as CSSProperties}>
        {tabs.filter((t) => !sideOf(t)).map((t) => {
          const box = placed?.boxes[t.id];
          return (
            <Pane
              key={t.id}
              tab={t}
              on={visible && !!box}
              mine={t.id === active}
              all={!!group?.typeInAll && isTerminal(t)}
              many={!!box && !!group && panes(group.layout).length > 1}
              style={box && { left: `${box.x * 100}%`, top: `${box.y * 100}%`, width: `${box.w * 100}%`, height: `${box.h * 100}%` }}
            />
          );
        })}
        {group && placed?.dividers.map((d) => <Handle key={d.path} group={group.id} d={d} stage={stage} />)}
      </div>
      {current && group && <Foot tab={current} group={group} />}
    </div>
  );
}

function newItems(snap: Snapshot): MenuItem[] {
  const cord = (h: Host) => snap.keys.find((k) => k.id === defaultProfile(h).keyId)?.cord;
  return [
    { heading: "Connect to" },
    ...[...snap.hosts].sort(byUse).slice(0, 12).map((h): MenuItem => ({ label: h.name, mark: <Cursor cord={cord(h)} />, run: () => void connectHost(h.id, { app: "builtin", another: true }) })),
    "line",
    { label: `Terminal on this ${COMPUTER}`, icon: "laptop", note: keyHint("local"), run: openLocal },
    { label: "Find a host\u2026", icon: "search", note: keyHint("palette"), run: () => set({ palette: true }) },
  ];
}

function GroupTab({ g, tabs, snap, on }: { g: Group; tabs: Tab[]; snap: Snapshot; on: boolean }) {
  const ids = panes(g.layout);
  const all = ids.map((id) => tabs.find((t) => t.id === id)).filter((t) => !!t);
  const front = all.find((t) => t.id === g.front) ?? all[0];
  if (!front) return null;
  const { host, profile, key, place } = look(front, snap);
  const names = [...new Set(all.map((t) => look(t, snap).place))];
  const lone = all.length === 1 ? paneNote(front) : "";
  const note = lone || (host && host.profiles.length > 1 ? profile?.name : "");
  return (
    <div className={cx("tab", on && "on", all.some((t) => t.unread) && "unread", all.some((t) => t.prompts.length) && !on && "asking")}>
      <button type="button" role="tab" aria-selected={on} title={[names.length > 1 ? names.join(", ") : profile && address(profile), all.length > 1 && plural(all.length, "pane")].filter(Boolean).join(", ")} onClick={() => showTab(front.id)} onAuxClick={(e) => e.button === 1 && requestClose(ids)}>
        <span>{names.length > 1 ? names.join(", ") : place}</span>
        {note && <small>{note}</small>}
        <Cursor cord={key?.cord} state={shape(front)} />
      </button>
      <IconButton icon="close" size={13} label={`Close ${place}`} onClick={() => requestClose(ids)} />
    </div>
  );
}

/** The line between two panes. Drag it, use the arrow keys, or double-click to share evenly. */
function Handle({ group, d, stage }: { group: string; d: Divider; stage: React.RefObject<HTMLDivElement | null> }) {
  const row = d.dir === "row";
  const at = row ? (d.x - d.whole.x) / d.whole.w : (d.y - d.whole.y) / d.whole.h;
  const start = (e: PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const el = e.currentTarget;
    const r = stage.current!.getBoundingClientRect();
    el.setPointerCapture(e.pointerId);
    const move = (ev: globalThis.PointerEvent) => {
      const p = row ? (ev.clientX - r.left) / r.width : (ev.clientY - r.top) / r.height;
      resizePanes(group, d.path, row ? (p - d.whole.x) / d.whole.w : (p - d.whole.y) / d.whole.h);
    };
    const end = () => el.removeEventListener("pointermove", move);
    el.addEventListener("pointermove", move);
    el.addEventListener("lostpointercapture", end, { once: true });
  };
  return (
    <div
      className={cx("divider", row ? "divider-row" : "divider-column")}
      role="separator"
      aria-orientation={row ? "vertical" : "horizontal"}
      aria-label="Resize panes"
      aria-valuenow={Math.round(at * 100)}
      tabIndex={0}
      style={{ left: `${d.x * 100}%`, top: `${d.y * 100}%`, zIndex: Math.max(5, 9 - d.path.length), ...(row ? { height: `${d.h * 100}%` } : { width: `${d.w * 100}%` }) }}
      onPointerDown={start}
      onDoubleClick={() => resizePanes(group, d.path, 0.5)}
      onKeyDown={(e) => {
        const by = { ArrowLeft: -0.03, ArrowUp: -0.03, ArrowRight: 0.03, ArrowDown: 0.03 }[e.key];
        if (!by) return;
        e.preventDefault();
        resizePanes(group, d.path, at + by);
      }}
    />
  );
}

interface PaneProps {
  tab: Tab;
  /** On screen. */
  on: boolean;
  /** The pane the user is in. */
  mine: boolean;
  /** Receives what is typed in any pane. */
  all: boolean;
  /** Shares the tab with others, so it needs a name. */
  many: boolean;
  style?: CSSProperties;
}

function Pane({ tab, on, mine, all, many, style }: PaneProps) {
  const snap = useStore((s) => s.snap)!;
  const { key, place } = look(tab, snap);
  const note = paneNote(tab);
  return (
    <section
      className={cx("pane", !on && "pane-off", many && mine && "pane-mine", all && "pane-all")}
      style={style}
      role="tabpanel"
      aria-label={note ? `${place}, ${note}` : place}
      aria-hidden={!on}
      onPointerDownCapture={() => focusPane(tab.id)}
      onFocusCapture={() => focusPane(tab.id)}
    >
      {many && (
        <header className="pane-head">
          <strong>{note || place}</strong>
          <Cursor cord={key?.cord} state={shape(tab)} />
          {note && <small>{place}</small>}
          <span className="grow" />
          {all && <small className="pane-typing">Typing here too</small>}
          <IconButton icon="close" size={12} label={`Close ${note || "terminal"} on ${place}`} onClick={() => requestClose([tab.id])} />
        </header>
      )}
      <div className="pane-body">
        {isTerminal(tab) ? <Term tab={tab} on={on} mine={mine} /> : tab.pane.kind === "files" ? <Files tab={tab} on={on} mine={mine} /> : <Server tab={tab} on={on} />}
        <Link tab={tab} mine={mine} />
      </div>
    </section>
  );
}

/** What there is to say about the connection of a pane, over the pane itself. */
export function Link({ tab, mine }: { tab: Tab; mine: boolean }) {
  const kept = tab.opened && !tab.prompts.length;
  if (tab.state === "connecting") return kept ? <Again tab={tab} /> : <Progress tab={tab} />;
  if (tab.state === "ended" && !tab.resting) return kept ? <EndedStrip tab={tab} mine={mine} /> : <Failed tab={tab} mine={mine} />;
  return null;
}

function Term({ tab, on, mine }: { tab: Tab; on: boolean; mine: boolean }) {
  const el = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const [finding, setFinding] = useState(false);
  const s = useMemo(() => session(tab.id), [tab.id]);
  /** Telnet or a serial port, which have a break and nothing beside the terminal. */
  const plain = tab.pane.kind === "shell" ? [profileOf(tab)].find((p) => p && !isSsh(p)) : undefined;

  useEffect(() => {
    if (!on) {
      s.show(false);
      return;
    }
    let live = true;
    // Measure with the real font, or the first screenful is laid out for the wrong one.
    const size = get().snap!.settings.terminal.fontSize;
    void Promise.race([document.fonts.load(`${size}px "Commit Mono"`), new Promise((r) => setTimeout(r, 800))]).then(() => {
      if (!live || !el.current) return;
      s.mount(el.current);
      s.show(true);
      // Closing another tab, for example, leaves the keyboard with nobody.
      if (document.activeElement === document.body && get().activeTab === tab.id && get().view === "sessions") s.term.focus();
    });
    return () => void (live = false);
  }, [on, s, tab.id]);
  useSize(el, () => on && s.fit());

  useEffect(() => {
    if (!on || !mine) return;
    const find = () => setFinding(true);
    addEventListener("patchbay:find", find);
    return () => removeEventListener("patchbay:find", find);
  }, [on, mine]);

  const now = menu && s.running();
  return (
    <>
      {finding && <Find tabId={tab.id} onClose={() => { setFinding(false); s.search.clearDecorations(); s.term.focus(); }} />}
      <div
        ref={el}
        className="term"
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      />
      {on && tab.asks && <PasswordOffer key={String(tab.asks.refused)} tab={tab} mine={mine} />}
      {menu && (
        <Menu
          at={menu}
          label="Terminal"
          onClose={() => setMenu(null)}
          items={[
            { label: "Copy", icon: "copy", note: keyHint("copy"), disabled: !s.term.hasSelection(), run: () => s.copy() },
            { label: "Paste", note: keyHint("paste"), disabled: tab.state !== "connected", run: () => void s.paste() },
            { label: "Select all", note: keyHint("select-all"), run: () => s.term.selectAll() },
            "line",
            { label: "Find\u2026", icon: "search", note: keyHint("find"), run: () => setFinding(true) },
            ...(now ? [{ label: `Tell me when ${now.name} is done`, icon: "bell" as const, checked: now.asked, run: () => { s.askWhenDone(!now.asked); if (!now.asked) void permit(); s.term.focus(); } }] : []),
            { label: "Clear scrollback", run: () => { s.term.clear(); s.term.focus(); } },
            ...(plain ? [{ label: "Send a break", disabled: tab.state !== "connected", run: () => { void sendBreak(tab); s.term.focus(); } }] : []),
            ...(plain?.protocol === "serial" ? [] : ["line", { label: "Split right", icon: "splitRight", note: keyHint("split-right"), run: () => splitPane("row") }, { label: "Split down", icon: "splitDown", note: keyHint("split-down"), run: () => splitPane("column") }] satisfies MenuItem[]),
          ]}
        />
      )}
    </>
  );
}

function Find({ tabId, onClose }: { tabId: string; onClose: () => void }) {
  const [text, setText] = useState("");
  const [count, setCount] = useState<{ at: number; of: number } | null>(null);
  const s = session(tabId);
  const opts = { decorations: { matchOverviewRuler: "#c68206", activeMatchColorOverviewRuler: "#c68206", matchBackground: "#6b5a2a", activeMatchBackground: "#c68206" } };
  useEffect(() => {
    const d = s.search.onDidChangeResults((r) => setCount({ at: r.resultIndex + 1, of: r.resultCount }));
    return () => d.dispose();
  }, [s]);
  return (
    <form className="find" role="search" onSubmit={(e) => { e.preventDefault(); s.search.findNext(text, opts); }}>
      <Icon name="search" size={14} />
      <input
        autoFocus
        aria-label="Find in terminal"
        placeholder="Find"
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          s.search.findPrevious(e.target.value, { ...opts, incremental: true });
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") onClose();
          if (e.key === "Enter") {
            e.preventDefault();
            if (e.shiftKey) s.search.findNext(text, opts);
            else s.search.findPrevious(text, opts);
          }
        }}
      />
      <small>{text && count ? (count.of ? `${count.at} of ${count.of}` : "Not found") : ""}</small>
      <IconButton icon="close" size={13} label="Close find" onClick={onClose} />
    </form>
  );
}

const hopNames = (tab: Tab, snap: Snapshot): string[] => {
  const { host, profile } = look(tab, snap);
  const jumps = profile?.jumps.map((j) => (j.kind === "host" ? (snap.hosts.find((h) => h.id === j.hostId)?.name ?? "Jump host") : j.hostname)) ?? [];
  const names = [...jumps, host?.name ?? "Host"];
  // Jump hosts can have jump hosts of their own. Only the engine knows the full route.
  const hops = tab.stage?.hops ?? names.length;
  return hops > names.length ? [...Array.from({ length: hops - names.length }, (_, i) => `Jump host ${i + 1}`), ...names] : names;
};

function Progress({ tab }: { tab: Tab }) {
  const snap = useStore((s) => s.snap)!;
  const { key, profile } = look(tab, snap);
  if (!tab.hostId) return null;
  return (
    <div className="cover">
      <div className="cover-in">
        <Route stage={tab.stage} names={hopNames(tab, snap)} cord={key?.cord} state="busy" />
        {tab.prompts.length ? (
          tab.prompts.slice(0, 1).map((p) => <PromptCard key={p.id} id={p.id} q={p.question} keys={snap.keys} />)
        ) : (
          <div className="working">
            <p role="status">{profile?.protocol === "serial" ? "Opening the port" : stageSays(tab.stage?.stage ?? "resolving", tab.pane.kind === "files")}</p>
            <p className="muted">{profile && address(profile)}</p>
            <Button onClick={() => link(tab.id).disconnect()}>Cancel</Button>
          </div>
        )}
      </div>
    </div>
  );
}

/** Reconnecting by itself. What was on screen stays readable. */
function Again({ tab }: { tab: Tab }) {
  return (
    <div className="ended" role="status">
      <span className="spinner" aria-hidden />
      <strong className="grow">Connecting again</strong>
      <Button small onClick={() => link(tab.id).disconnect()}>Stop</Button>
    </div>
  );
}

function useClock(on: boolean) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (!on) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [on]);
}

function useFocusOnce(on: boolean) {
  const ref = useRef<HTMLButtonElement>(null);
  const showing = useStore((s) => s.view === "sessions" || s.view === "files");
  useEffect(() => {
    if (on && showing && !document.querySelector("dialog[open]")) ref.current?.focus();
  }, [on, showing]);
  return ref;
}

function EndedStrip({ tab, mine }: { tab: Tab; mine: boolean }) {
  const again = useFocusOnce(mine);
  useClock(!!tab.again);
  const l = link(tab.id);
  if (tab.again) {
    const left = Math.max(1, Math.ceil((tab.again.at - Date.now()) / 1000));
    return (
      <div className="ended" role="status">
        <div className="grow"><strong>{tab.error?.message}</strong><small>Trying again in {duration(left * 1000)}</small></div>
        <Button small ref={again} icon="reload" onClick={() => l.retry(true)}>Try now</Button>
        <Button small tone="ghost" onClick={() => l.retry(false)}>Stop</Button>
      </div>
    );
  }
  const plain = tab.pane.kind === "shell" && !isSsh(profileOf(tab));
  const what = tab.pane.kind === "container" && tab.pane.logs ? "The log" : tab.pane.kind === "database" ? tab.pane.name : plain ? "The connection" : "The shell";
  return (
    <div className="ended" role="status">
      <div className="grow">
        <strong>{tab.error ? tab.error.message : tab.byUser ? "Disconnected" : tab.exitStatus ? `${what} ended with status ${tab.exitStatus}` : `${what} ended`}</strong>
        {tab.error?.hint && <small>{tab.error.hint}</small>}
      </div>
      <Button small ref={again} tone="primary" icon="reload" onClick={() => void l.connect()}>{tab.pane.kind === "local" ? "Open again" : "Reconnect"}</Button>
      <Button small tone="ghost" onClick={() => closeTab(tab.id)}>Close</Button>
    </div>
  );
}

/** It never opened, so there is nothing else to show. */
function Failed({ tab, mine }: { tab: Tab; mine: boolean }) {
  const snap = useStore((s) => s.snap)!;
  const { host, key } = look(tab, snap);
  const again = useFocusOnce(mine);
  const local = tab.pane.kind === "local";
  const wrongSignIn = tab.error?.code === "authFailed" || tab.error?.code === "keyMissing";
  return (
    <div className="cover">
      <div className="cover-in">
        {!local && <Route stage={tab.stage} names={hopNames(tab, snap)} cord={key?.cord} state="failed" />}
        <div className="failure" role="alert">
          <h3>{tab.error?.code === "cancelled" ? "Connection cancelled" : (tab.error?.message ?? "Not connected")}</h3>
          {tab.error?.hint && <p>{tab.error.hint}</p>}
        </div>
        <div className="row">
          <Button ref={again} tone="primary" icon="reload" disabled={!host && !local} onClick={() => void link(tab.id).connect()}>Try again</Button>
          {host && <Button icon="edit" onClick={() => set({ sheet: { host, profileId: tab.profileId } })}>Edit host</Button>}
          {host && wrongSignIn && <Button icon="key" onClick={() => set({ pickKeyFor: host.id })}>Use another key</Button>}
          <Button tone="ghost" onClick={() => closeTab(tab.id)}>Close</Button>
        </div>
      </div>
    </div>
  );
}

/** Saved commands, put on the command line for the user to look at before pressing Return. */
export function commandItems(tab: Tab, snap: Snapshot): MenuItem[] {
  const ready = tab.state === "connected" && isTerminal(tab);
  return [
    ...(snap.commands.length ? [{ heading: "Type in this terminal" }, ...snap.commands.map((c): MenuItem => ({ label: c.name, icon: "enter", disabled: !ready, run: () => session(tab.id).insert(c.command) })), "line" as const] : []),
    { label: "Save a command\u2026", icon: "plus", run: () => set({ commandSheet: {} }) },
    { label: "Run on several hosts\u2026", icon: "commands", run: () => set({ runSheet: { name: "", command: "" } }) },
  ];
}

function Foot({ tab, group }: { tab: Tab; group: Group }) {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const { profile } = look(tab, snap);
  useClock(true);
  const on = tab.state === "connected";
  const local = tab.pane.kind === "local";
  const ssh = !local && isSsh(profile);
  const serial = !local && profile?.protocol === "serial";
  const ids = panes(group.layout);
  /** Until the first sign-in there is nothing to look at or to split. */
  const been = tab.opened || ids.length > 1;
  const terminals = ids.filter((id) => tabs.some((t) => t.id === id && isTerminal(t)));
  const shows = (kind: string) => ids.some((id) => tabs.some((t) => t.id === id && t.pane.kind === kind && t.hostId === tab.hostId));
  return (
    <footer className="foot">
      <span className={cx(on && "strong on")}>{on ? `${local ? "Open" : "Connected"} for ${duration(Date.now() - tab.since)}` : tab.state === "connecting" ? "Connecting" : "Not connected"}</span>
      {group.typeInAll ? (
        <button type="button" className="foot-all" onClick={() => typeInAll(false)}>Typing in all {terminals.length} terminals<Icon name="close" size={12} /></button>
      ) : (
        <>
          {profile && !local && <span className="foot-address">{address(profile)}</span>}
          {on && profile?.protocol === "telnet" && <span className="foot-tech">Not encrypted</span>}
          {on && serial && <span className="foot-tech">{lineCode(profile)}</span>}
          {tab.info && on && ssh && <span className="foot-tech" title={`${tab.info.serverVersion}\nKey exchange: ${tab.info.keyExchange}\nCipher: ${tab.info.cipher}\nHost key: ${tab.info.hostKeyFingerprint}${tab.info.vouchedBy ? `\nVouched for by: ${tab.info.vouchedBy}` : ""}`}>Signed in with {tab.info.signedInWith}</span>}
        </>
      )}
      <span className="grow" />
      {on && serial && <button type="button" title="The long pause that a router or a boot loader listens for" onClick={() => void sendBreak(tab)}>Send a break</button>}
      {been && ssh && <button type="button" aria-pressed={shows("files")} title={`Files, ${keyHint("files")}`} onClick={() => togglePane("files")}>Files</button>}
      {been && ssh && <button type="button" aria-pressed={shows("server")} title={`Server status, ${keyHint("server")}`} onClick={() => togglePane("server")}>Status</button>}
      {been && <MenuButton label="Commands" items={() => commandItems(tab, snap)}>Commands</MenuButton>}
      {been && !serial && <MenuButton
        label="Split"
        items={() => [
          { label: "Split right", icon: "splitRight", note: keyHint("split-right"), run: () => splitPane("row") },
          { label: "Split down", icon: "splitDown", note: keyHint("split-down"), run: () => splitPane("column") },
          "line",
          { label: "Type in all panes", icon: "keyboard", note: keyHint("type-in-all"), disabled: terminals.length < 2, checked: group.typeInAll, run: () => typeInAll() },
        ]}
      >
        Split
      </MenuButton>}
      {on ? (
        <button type="button" onClick={() => link(tab.id).disconnect()}>Disconnect</button>
      ) : been && tab.state === "ended" ? (
        <button type="button" className="strong" onClick={() => void link(tab.id).connect()}>Reconnect</button>
      ) : null}
    </footer>
  );
}
