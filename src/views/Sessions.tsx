import { type CSSProperties, useEffect, useMemo, useRef, useState } from "react";
import { PromptCard, Route, STAGES } from "../components/Connecting";
import { Icon } from "../components/Icon";
import { Jack } from "../components/Jack";
import { ask } from "../components/Overlays";
import { Button, IconButton, Menu, type MenuAt, MenuButton, type MenuItem, cx, useSize } from "../components/ui";
import { duration } from "../lib/format";
import { address, byUse, defaultProfile } from "../lib/hosts";
import { type Tab, get, set, useStore } from "../lib/store";
import type { Host, Snapshot } from "../lib/types";
import { closeTab, connectHost, eachSession, session, showTab, terminalTheme } from "../terminal/sessions";
import { TERMINAL_THEMES } from "../terminal/themes";

function look(t: Tab, snap: Snapshot) {
  const host = snap.hosts.find((h) => h.id === t.hostId);
  const profile = host?.profiles.find((p) => p.id === t.profileId) ?? (host && defaultProfile(host));
  const keyId = t.keyId ?? (profile?.auth === "key" ? profile.keyId : null);
  return { host, profile, key: snap.keys.find((k) => k.id === keyId) };
}

/** Closing a live session ends whatever is running in it, so that is confirmed first. */
export function requestClose(id: string) {
  const { tabs, snap } = get();
  const t = tabs.find((x) => x.id === id);
  if (!t) return;
  if (t.state !== "connected" || !snap?.settings.confirmClose) return closeTab(id);
  ask({
    title: `Disconnect from ${look(t, snap).host?.name ?? "this host"}?`,
    body: <p>Programs running in this terminal will stop, unless they run inside tmux or screen.</p>,
    action: "Disconnect",
    run: () => closeTab(id),
  });
}

export function Sessions({ visible }: { visible: boolean }) {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.activeTab);
  const sidebar = useStore((s) => s.sidebar);
  const current = tabs.find((t) => t.id === active);

  // New font, colours or theme: every open terminal follows at once.
  const appLook = useStore((s) => s.look);
  const terminal = snap.settings.terminal;
  useEffect(() => {
    eachSession((s) => s.apply(terminal));
  }, [terminal, appLook]);

  return (
    <div className="sessions" hidden={!visible}>
      {tabs.length > 0 && (
        <header className={cx("tabs", !sidebar && "tabs-inset")} data-tauri-drag-region="deep">
          {!sidebar && <IconButton icon="hosts" label="Show the sidebar" onClick={() => set({ sidebar: true })} />}
          <div role="tablist" aria-label="Open sessions">
            {tabs.map((t) => {
              const { host, profile, key } = look(t, snap);
              return (
                <div key={t.id} className={cx("tab", t.id === active && "on", t.unread && "unread")}>
                  <button type="button" role="tab" aria-selected={t.id === active} title={profile && address(profile)} onClick={() => showTab(t.id)} onAuxClick={(e) => e.button === 1 && requestClose(t.id)}>
                    <Jack size={15} cord={key?.cord} state={t.state === "connected" ? "live" : t.state === "connecting" ? "busy" : t.error ? "failed" : "idle"} />
                    <span>{host?.name ?? "Deleted host"}</span>
                    {host && host.profiles.length > 1 && <small>{profile?.name}</small>}
                  </button>
                  <IconButton icon="close" size={13} label={`Close ${host?.name ?? "session"}`} onClick={() => requestClose(t.id)} />
                </div>
              );
            })}
          </div>
          <MenuButton
            className="icon-btn"
            label="Open another session"
            items={(): MenuItem[] => [
              { heading: "Connect to" },
              ...[...snap.hosts].sort(byUse).slice(0, 12).map((h): MenuItem => ({ label: h.name, mark: <Jack size={15} cord={snap.keys.find((k) => k.id === defaultProfile(h).keyId)?.cord} />, run: () => void connectHost(h.id, { app: "builtin", another: true }) })),
              "line",
              { label: "Find a host\u2026", icon: "search", note: "\u2318K", run: () => set({ palette: true }) },
            ]}
          >
            <Icon name="plus" />
          </MenuButton>
        </header>
      )}
      <div className="stage" style={{ "--term-bg": TERMINAL_THEMES[terminalTheme(terminal)].background } as CSSProperties}>
        {tabs.map((t) => <Pane key={t.id} tab={t} on={visible && t.id === active} />)}
        {!tabs.length && <NoSessions hosts={[...snap.hosts].sort(byUse).slice(0, 6)} snap={snap} />}
      </div>
      {current && <StatusBar tab={current} />}
    </div>
  );
}

function NoSessions({ hosts, snap }: { hosts: Host[]; snap: Snapshot }) {
  return (
    <div className="empty">
      <h2>No open sessions</h2>
      <p>{hosts.length ? "Pick a host to open a terminal on it." : "Add a host first, then connect to it with one click."}</p>
      {hosts.length ? (
        <ul className="pick-list">
          {hosts.map((h) => (
            <li key={h.id}>
              <button type="button" onClick={() => void connectHost(h.id, { app: "builtin" })}>
                <Jack cord={snap.keys.find((k) => k.id === defaultProfile(h).keyId)?.cord} />
                <span className="grow"><strong>{h.name}</strong><small>{address(defaultProfile(h))}</small></span>
                <Icon name="right" />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <Button tone="primary" icon="plus" onClick={() => set({ sheet: { host: null } })}>New host</Button>
      )}
    </div>
  );
}

function Pane({ tab, on }: { tab: Tab; on: boolean }) {
  const el = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const [finding, setFinding] = useState(false);
  const s = useMemo(() => session(tab.id), [tab.id]);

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
    });
    return () => void (live = false);
  }, [on, s]);
  useSize(el, () => on && s.fit());

  useEffect(() => {
    if (!on) return;
    const find = () => setFinding(true);
    addEventListener("patchbay:find", find);
    return () => removeEventListener("patchbay:find", find);
  }, [on]);

  return (
    <div className={cx("pane", !on && "pane-off")} role="tabpanel" aria-hidden={!on}>
      {finding && <Find tabId={tab.id} onClose={() => { setFinding(false); s.search.clearDecorations(); s.term.focus(); }} />}
      <div
        ref={el}
        className="term"
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      />
      {tab.state === "connecting" && <Progress tab={tab} />}
      {tab.state === "ended" && <Ended tab={tab} />}
      {menu && (
        <Menu
          at={menu}
          label="Terminal"
          onClose={() => setMenu(null)}
          items={[
            { label: "Copy", icon: "copy", note: "\u2318C", disabled: !s.term.hasSelection(), run: () => s.copy() },
            { label: "Paste", note: "\u2318V", disabled: tab.state !== "connected", run: () => void s.paste() },
            { label: "Select all", note: "\u2318A", run: () => s.term.selectAll() },
            "line",
            { label: "Find\u2026", icon: "search", note: "\u2318F", run: () => setFinding(true) },
            { label: "Clear scrollback", run: () => { s.term.clear(); s.term.focus(); } },
          ]}
        />
      )}
    </div>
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
  return (
    <div className="cover">
      <div className="cover-in">
        <Route stage={tab.stage} names={hopNames(tab, snap)} cord={key?.cord} state="busy" />
        {tab.prompts.length ? (
          tab.prompts.slice(0, 1).map((p) => <PromptCard key={p.id} id={p.id} q={p.question} keys={snap.keys} />)
        ) : (
          <div className="working">
            <p role="status">{STAGES[tab.stage?.stage ?? "resolving"]}</p>
            <p className="muted">{profile && address(profile)}</p>
            <Button onClick={() => session(tab.id).disconnect()}>Cancel</Button>
          </div>
        )}
      </div>
    </div>
  );
}

function Ended({ tab }: { tab: Tab }) {
  const snap = useStore((s) => s.snap)!;
  const { host, key } = look(tab, snap);
  const again = useRef<HTMLButtonElement>(null);
  const on = useStore((s) => s.activeTab === tab.id && s.view === "sessions");
  useEffect(() => {
    if (on && !document.querySelector("dialog[open]")) again.current?.focus();
  }, [on]);
  const s = session(tab.id);
  const wrongSignIn = tab.error?.code === "authFailed" || tab.error?.code === "keyMissing";
  const buttons = (
    <div className="row">
      <Button ref={again} tone="primary" icon="reload" disabled={!host} onClick={() => void s.connect()}>{tab.opened ? "Reconnect" : "Try again"}</Button>
      {host && !tab.opened && <Button icon="edit" onClick={() => set({ sheet: { host, profileId: tab.profileId } })}>Edit host</Button>}
      {host && wrongSignIn && <Button icon="key" onClick={() => set({ pickKeyFor: host.id })}>Use another key</Button>}
      <Button tone="ghost" onClick={() => closeTab(tab.id)}>Close tab</Button>
    </div>
  );
  if (tab.opened) {
    // The scrollback is still worth reading, so this only takes a strip at the bottom.
    return (
      <div className="ended" role="status">
        <div className="grow">
          <strong>{tab.error ? tab.error.message : tab.byUser ? "Disconnected" : tab.exitStatus ? `The shell ended with status ${tab.exitStatus}` : "The shell ended"}</strong>
          {tab.error?.hint && <small>{tab.error.hint}</small>}
        </div>
        {buttons}
      </div>
    );
  }
  const cancelled = tab.error?.code === "cancelled";
  return (
    <div className="cover">
      <div className="cover-in">
        <Route stage={tab.stage} names={hopNames(tab, snap)} cord={key?.cord} state="failed" />
        <div className="failure" role="alert">
          <h3>{cancelled ? "Connection cancelled" : tab.error?.message}</h3>
          {tab.error?.hint && <p>{tab.error.hint}</p>}
        </div>
        {buttons}
      </div>
    </div>
  );
}

function StatusBar({ tab }: { tab: Tab }) {
  const snap = useStore((s) => s.snap)!;
  const { profile } = look(tab, snap);
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const on = tab.state === "connected";
  return (
    <footer className="status">
      <span className={cx("status-state", on && "on")}>{on ? `Connected for ${duration(Date.now() - tab.since)}` : tab.state === "connecting" ? "Connecting" : "Not connected"}</span>
      {profile && <span>{address(profile)}</span>}
      {tab.info && on && <span>Signed in with {tab.info.signedInWith}</span>}
      {tab.info && on && <span className="status-tech" title={`${tab.info.serverVersion}\nKey exchange: ${tab.info.keyExchange}\nHost key: ${tab.info.hostKeyFingerprint}`}>{tab.info.cipher.replace("@openssh.com", "")}</span>}
      <span className="grow" />
      {on ? (
        <button type="button" className="link" onClick={() => session(tab.id).disconnect()}><Icon name="unplug" size={13} /> Disconnect</button>
      ) : tab.state === "ended" ? (
        <button type="button" className="link" onClick={() => void session(tab.id).connect()}><Icon name="reload" size={13} /> Reconnect</button>
      ) : null}
    </footer>
  );
}
