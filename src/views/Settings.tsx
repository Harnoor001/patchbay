import { type ReactNode, useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { Cursor } from "../components/Cursor";
import { Page } from "../components/Page";
import { lookForUpdate, lookToday, updateNow } from "../components/updates";
import { Button, Check, Dialog, Field, IconButton, SecretInput, Segmented } from "../components/ui";
import { duration, list, plural } from "../lib/format";
import { SIZES, nextSize } from "../lib/sizes";
import { asError, ipc } from "../lib/ipc";
import { COMPUTER, SYSTEM, SYSTEM_SETTINGS, VAULT, baseName, isWindows } from "../lib/platform";
import { attempt, choose, refresh, saveSettings, toast, useStore } from "../lib/store";
import { type Allowed, allowed, permit } from "../lib/tell";
import type { TerminalSettings } from "../lib/types";
import { PALETTES, terminalColours } from "../terminal/themes";
import { terminalTheme } from "../terminal/sessions";
import { Authorities } from "./Authorities";
import { restoreKey } from "./Keys";

const FONTS = ["", ...(isWindows ? ["Cascadia Mono", "Cascadia Code", "Consolas"] : ["SF Mono", "Menlo", "Monaco"]), "JetBrains Mono", "Fira Code", "MesloLGS NF"];

/** Every settings page has a name in the list and its controls beside it. */
export function Settings() {
  const hidden = useStore((s) => s.snap!.keys.filter((k) => k.hidden).length);
  const picked = useStore((s) => s.chosen.settings);
  const pages: { id: string; name: string; page: () => ReactNode }[] = [
    { id: "look", name: "Appearance", page: () => <Look /> },
    { id: "terminal", name: "Terminal", page: () => <TerminalPage /> },
    { id: "open", name: "Opening a host", page: () => <OpenIn /> },
    { id: "notifications", name: "Notifications", page: () => <Notifications /> },
    { id: "protection", name: "Protection", page: () => <Protection /> },
    { id: "authorities", name: "Authorities", page: () => <Authorities /> },
    { id: "config", name: "SSH config", page: () => <ConfigImport /> },
    { id: "backup", name: "Backup", page: () => <Backup /> },
    ...(hidden ? [{ id: "removed", name: "Removed keys", page: () => <Removed /> }] : []),
    { id: "privacy", name: "Privacy", page: () => <Privacy /> },
    { id: "updates", name: "Updates", page: () => <Updates /> },
  ];
  const current = pages.find((p) => p.id === picked) ?? pages[0];
  return (
    <Page
      label="Settings"
      wide
      groups={[{ id: "settings", names: pages.map((p) => ({ id: p.id, name: p.name, state: null })) }]}
      chosen={current.id}
      onChoose={(id) => choose("settings", id)}
      panel={<div key={current.id} className="settings">{current.page()}</div>}
    />
  );
}

function OpenIn() {
  const snap = useStore((s) => s.snap)!;
  const s = snap.settings;
  return (
    <>
      <div className="choices" role="radiogroup" aria-label="Where connections open">
          {[{ id: "builtin", name: "Open it in Patchbay", note: "Uses saved passwords and passphrases, shows live status, and reconnects in place." }, ...snap.terminals.map((x) => ({ id: x.id, name: `Open it in ${x.name}`, note: "Runs ssh there. Saved passwords cannot be passed on, so you type them in that window." }))].map((o) => (
            <label key={o.id} className={s.openIn === o.id ? "on" : ""}>
              <input type="radio" name="open-in" checked={s.openIn === o.id} onChange={() => saveSettings((x) => ({ ...x, openIn: o.id }))} />
              <span><strong>{o.name}</strong><small>{o.note}</small></span>
            </label>
          ))}
        </div>
        <p className="muted">For a single connection, choose from the host’s own menu instead.</p>
    </>
  );
}

function Notifications() {
  const s = useStore((x) => x.snap!.settings);
  const [state, setState] = useState<Allowed | null>(null);
  useEffect(() => {
    const look = () => void allowed().then(setState);
    look();
    // The user may come back from the settings of the system.
    addEventListener("focus", look);
    return () => removeEventListener("focus", look);
  }, []);
  const times = [{ value: "0", label: "Never" }, { value: "30", label: "30 s" }, { value: "60", label: "1 min" }, { value: "300", label: "5 min" }, { value: "1800", label: "30 min" }];
  if (!times.some((t) => t.value === String(s.tellAfter))) times.push({ value: String(s.tellAfter), label: duration(s.tellAfter * 1000) });
  return (
    <>
      <div className="tell-after">
        <h2>Tell me when a command is done that ran for more than</h2>
        <Segmented label="Tell me after" value={String(s.tellAfter)} onChange={(t) => saveSettings((x) => ({ ...x, tellAfter: Number(t) }))} options={times} />
        <p className="muted">Only while you are doing something else. Copies count too, and so do programs that ask the terminal for a notification.</p>
      </div>
      {state === "ask" && <div className="row"><Button tone="primary" onClick={() => void permit().then(() => allowed().then(setState))}>Allow notifications</Button><span className="muted">macOS asks you once.</span></div>}
      {state === "off" && (
        <div className="failure">
          <h3>{SYSTEM} does not let Patchbay show notifications</h3>
          <p>Until you allow them, you see everything here in the window only.</p>
          <div className="row"><Button small tone="primary" onClick={() => void attempt(ipc.call("open_notification_settings"))}>Open {SYSTEM_SETTINGS}</Button></div>
        </div>
      )}
      {state === "on" && <div className="row"><Button onClick={() => void attempt(ipc.call("notify", { title: "This is how it looks", body: "Patchbay tells you when something is done.", about: "" }))}>Show me one</Button></div>}
      <p className="muted">The status page of a server can also tell you when a GPU is free, when a disk is nearly full, or when a program ends that you started earlier.</p>
    </>
  );
}

function Look() {
  const s = useStore((x) => x.snap!.settings);
  return (
    <>
      <Segmented label="Theme" value={s.theme} onChange={(theme) => saveSettings((x) => ({ ...x, theme }))} options={[{ value: "system", label: "Match system" }, { value: "light", label: "Light" }, { value: "dark", label: "Dark" }]} />
        <div className="stepper" role="group" aria-label="Interface text size">
          <span className="grow"><strong>Text size</strong><small>The whole interface grows with it. The terminal&rsquo;s own size is on its page.</small></span>
          <Button disabled={s.interfaceSize <= SIZES[0]} aria-label="Smaller text" onClick={() => resize(-1)}><span className="a-small">A</span></Button>
          <output aria-live="polite">{s.interfaceSize}%</output>
          <Button disabled={s.interfaceSize >= SIZES.at(-1)!} aria-label="Larger text" onClick={() => resize(1)}><span className="a-large">A</span></Button>
        </div>
    </>
  );
}

function TerminalPage() {
  const s = useStore((x) => x.snap!.settings);
  const t = s.terminal;
  const edit = (c: Partial<TerminalSettings>) => saveSettings((x) => ({ ...x, terminal: { ...x.terminal, ...c } }));
  const colours = terminalColours(t.palette, terminalTheme(t));
  const [custom, setCustom] = useState(!FONTS.includes(t.fontFamily));
  return (
    <>
      <pre className="sample" style={{ background: colours.background, color: colours.foreground, fontFamily: `${t.fontFamily ? `"${t.fontFamily}", ` : ""}"Commit Mono", Menlo, "Cascadia Mono", Consolas, monospace`, fontSize: t.fontSize, lineHeight: t.lineHeight }}>
          <span style={{ color: colours.green }}>researcher@dgx</span>:<span style={{ color: colours.blue }}>~/runs</span>$ nvidia-smi -L{"\n"}
          GPU 0: <span style={{ color: colours.yellow }}>H100</span> <span style={{ color: colours.brightBlack }}># 0O 1lI |{"{}"}[]</span>{"\n"}
          <span style={{ color: colours.red }}>error</span> <span style={{ color: colours.magenta }}>warning</span> <span style={{ color: colours.cyan }}>note</span>
        </pre>
        <div className="form">
          <Field label="Font">
            {(id) => (
              <select id={id} className="input" value={custom ? "other" : t.fontFamily} onChange={(e) => { const other = e.target.value === "other"; setCustom(other); if (!other) edit({ fontFamily: e.target.value }); }}>
                {FONTS.map((f) => <option key={f} value={f}>{f || "Commit Mono"}</option>)}
                <option value="other">Another font</option>
              </select>
            )}
          </Field>
          <Field label="Size">{(id) => <input id={id} type="number" min={8} max={32} className="input" value={t.fontSize} onChange={(e) => { const n = Number(e.target.value); if (n >= 8 && n <= 32) edit({ fontSize: n }); }} />}</Field>
          {custom && <Field label="Font name" hint="Any monospaced font installed on this computer." wide>{(id, d) => <input id={id} aria-describedby={d} className="input" defaultValue={t.fontFamily} onBlur={(e) => edit({ fontFamily: e.target.value.trim() })} />}</Field>}
          <Field label="Line height">{(id) => <select id={id} className="input" value={t.lineHeight} onChange={(e) => edit({ lineHeight: Number(e.target.value) })}>{[1, 1.1, 1.2, 1.25, 1.35, 1.5].map((n) => <option key={n}>{n}</option>)}</select>}</Field>
          <Field label="Lines kept in scrollback">{(id) => <select id={id} className="input" value={t.scrollback} onChange={(e) => edit({ scrollback: Number(e.target.value) })}>{[1000, 5000, 10000, 50000, 100000].map((n) => <option key={n} value={n}>{n.toLocaleString("en-GB")}</option>)}</select>}</Field>
          <Field label="Cursor">{() => <Segmented label="Cursor" value={t.cursorStyle} onChange={(cursorStyle) => edit({ cursorStyle })} options={[{ value: "block", label: "Block" }, { value: "bar", label: "Bar" }, { value: "underline", label: "Underline" }]} />}</Field>
          <Field label="Colours">{(id) => <select id={id} className="input" value={PALETTES.some((p) => p.id === t.palette) ? t.palette : "patchbay"} onChange={(e) => edit({ palette: e.target.value })}>{PALETTES.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</select>}</Field>
          <Field label="Light or dark">{() => <Segmented label="Light or dark terminal" value={t.theme} onChange={(theme) => edit({ theme })} options={[{ value: "app", label: "Match app" }, { value: "dark", label: "Dark" }, { value: "light", label: "Light" }]} />}</Field>
        </div>
        <div className="checks">
          <Check checked={t.cursorBlink} onChange={(cursorBlink) => edit({ cursorBlink })}>Blink the cursor</Check>
          <Check checked={t.copyOnSelect} onChange={(copyOnSelect) => edit({ copyOnSelect })}>Copy text as soon as it is selected</Check>
          {!isWindows && <Check checked={t.optionAsMeta} onChange={(optionAsMeta) => edit({ optionAsMeta })}>Use Option as the Meta key</Check>}
          <Check checked={s.autoReconnect} onChange={(autoReconnect) => saveSettings((x) => ({ ...x, autoReconnect }))}>Reconnect by itself when the network drops</Check>
          <Check checked={s.restoreTabs} onChange={(restoreTabs) => saveSettings((x) => ({ ...x, restoreTabs }))}>Bring back my tabs when Patchbay opens</Check>
          <Check checked={s.confirmClose} onChange={(confirmClose) => saveSettings((x) => ({ ...x, confirmClose }))}>Ask before closing a connected session</Check>
        </div>
    </>
  );
}

function Removed() {
  const hidden = useStore((s) => s.snap!.keys).filter((k) => k.hidden);
  return (
    <>
      <p className="muted">Taken out of Patchbay. Their files are still on this computer.</p>
          <ul className="pick-list">
            {hidden.map((k) => (
              <li key={k.id} className="pick-row"><span className="grow"><strong>{k.name}<Cursor cord={k.cord} state="live" /></strong><small>{k.fileName}</small></span><Button small onClick={() => void restoreKey(k.id)}>Bring back</Button></li>
            ))}
          </ul>
    </>
  );
}

const Privacy = () => (
  <ul className="plain">
          <li>Private keys stay in their files and are only read to sign in. Uploads leave them out.</li>
          <li>Passwords and passphrases you choose to save go to {VAULT}, never to Patchbay&rsquo;s own files.</li>
          <li>Trusted servers are kept in ~/.ssh/known_hosts, shared with ssh.</li>
          <li>Patchbay connects only to the servers you ask it to, and to GitHub if you let it look for new versions. It has no account, sync or analytics.</li>
        </ul>
);

const resize = (by: number) => saveSettings((x) => ({ ...x, interfaceSize: nextSize(x.interfaceSize, by) }));

function Updates() {
  const snap = useStore((x) => x.snap)!;
  const [busy, setBusy] = useState(false);
  const found = useStore((x) => x.newer);
  const [latest, setLatest] = useState(false);
  const look = async () => {
    setBusy(true);
    const r = await attempt(lookForUpdate());
    setBusy(false);
    setLatest(r.ok && !r.value);
  };
  return (
    <>
      <p role="status">
        This is version {snap.version}. {found ? <>Version {found.version} is out. <button type="button" className="link" onClick={() => void attempt(ipc.call("open_url", { text: found.url }))}>See what is new</button></> : latest ? "There is no newer one." : "GitHub is asked for the version number of the newest release. Nothing about you or your servers is sent."}
      </p>
      <div className="row">
        {found && snap.canUpdate && <Button tone="primary" icon="download" busy={busy} onClick={() => updateNow(found, setBusy)}>Update now</Button>}
        <Button icon="reload" busy={busy && !found} disabled={busy} onClick={() => void look()}>Look for a new version</Button>
      </div>
      <div className="checks"><Check checked={snap.settings.updates === "on"} onChange={(on) => { saveSettings((x) => ({ ...x, updates: on ? "on" : "off" })); void lookToday(); }}>Look once a day and tell me</Check></div>
    </>
  );
}

/** Switches that matter if someone else is at the keyboard. Each one is agreed to in a system dialog. */
function Protection() {
  const { settings: s, canTouchId, approvedPrograms } = useStore((x) => x.snap)!;
  const [busy, setBusy] = useState(false);
  const change = async (name: string, on: boolean) => {
    setBusy(true);
    await attempt(ipc.call(name, { on }));
    await refresh();
    setBusy(false);
  };
  return (
    <>
      <div className="checks">
        {canTouchId && (
          <Check checked={s.touchId} disabled={busy} onChange={(on) => void change("set_touch_id", on)}>
            Ask for {isWindows ? "Windows Hello" : "Touch ID"} before using a saved password or passphrase
            <small>{isWindows ? "Once every five minutes. That is your face, your fingerprint or your PIN." : "Once every five minutes. Without a sensor, your Mac asks for your login password."}</small>
          </Check>
        )}
        <Check checked={s.offerPasswords} onChange={(offerPasswords) => saveSettings((x) => ({ ...x, offerPasswords }))}>
          Offer the saved password when sudo asks for it
          <small>A button appears beside the prompt. Nothing is entered until you press it.</small>
        </Check>
        <Check checked={s.localTerminal} disabled={busy} onChange={(on) => void change("set_local_terminal", on)}>Allow terminals on this {COMPUTER}</Check>
      </div>
      {approvedPrograms.length > 0 && (
        <>
          <p className="muted">Proxy commands you have allowed to run on this {COMPUTER}:</p>
          <ul className="pick-list approved">
            {approvedPrograms.map((p) => (
              <li key={p} className="pick-row"><code className="grow">{p}</code><IconButton icon="close" size={14} label={`Ask again before running ${p}`} onClick={() => void attempt(ipc.call("forget_program", { text: p })).then(() => refresh())} /></li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

const SHORTEST = 10;

function Backup() {
  const [open, setOpen] = useState<"make" | { token: string; name: string } | null>(null);
  const pick = async () => {
    const r = await attempt(ipc.call<{ token: string; name: string } | null>("pick_backup"));
    if (r.ok && r.value) setOpen(r.value);
  };
  return (
    <>
      <p className="muted">One encrypted file with your hosts, ports, commands and settings, to keep safe or move to another computer. Private keys are never in it.</p>
      <div className="row">
        <Button icon="download" onClick={() => setOpen("make")}>Make a backup</Button>
        <Button icon="import" onClick={() => void pick()}>Restore from a backup</Button>
      </div>
      {open === "make" ? <MakeBackup onClose={() => setOpen(null)} /> : open && <Restore {...open} onClose={() => setOpen(null)} />}
    </>
  );
}

function MakeBackup({ onClose }: { onClose: () => void }) {
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [passwords, setPasswords] = useState(false);
  const [busy, setBusy] = useState(false);
  const ready = pass.length >= SHORTEST && pass === again && !busy;
  const go = async () => {
    setBusy(true);
    const r = await attempt(ipc.call<string | null>("make_backup", { passphrase: pass, withPasswords: passwords }));
    setBusy(false);
    if (!r.ok || !r.value) return;
    toast(`Saved ${baseName(r.value)}.`);
    onClose();
  };
  return (
    <Dialog title="Make a backup" onClose={onClose} busy={busy} footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!ready} onClick={go}>Choose where to save</Button></>}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (ready) void go(); }}>
        <Field label="Passphrase" hint={`At least ${SHORTEST} characters. Without it, nobody can open the backup, and that includes you.`} wide>{(id, d) => <SecretInput id={id} describedBy={d} value={pass} onChange={setPass} autoFocus />}</Field>
        <Field label="Repeat passphrase" error={again && pass !== again ? "The two passphrases differ." : null} wide>{(id, d) => <SecretInput id={id} describedBy={d} value={again} onChange={setAgain} />}</Field>
        <div className="field-wide"><Check checked={passwords} onChange={setPasswords}>Include the passwords I saved in {VAULT}</Check></div>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

function Restore({ token, name, onClose }: { token: string; name: string; onClose: () => void }) {
  const [pass, setPass] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<{ hosts: number; kept: number; commands: number; passwords: number; missingKeys: string[] } | null>(null);
  const go = async () => {
    setBusy(true);
    try {
      setDone(await ipc.call("restore_backup", { token, passphrase: pass }));
      await refresh();
    } catch (e) {
      setError([asError(e).message, asError(e).hint].filter(Boolean).join(" "));
      setPass("");
    }
    setBusy(false);
  };
  if (done) {
    const added = ([[done.hosts, "host"], [done.commands, "command"], [done.passwords, "password"]] as const).filter(([n]) => n).map(([n, what]) => plural(n, what));
    return (
      <Dialog title="Backup restored" onClose={onClose} footer={<Button tone="primary" onClick={onClose}>Done</Button>}>
        <div className="prose">
          <p>{added.length ? `Added ${list(added)}.` : "There was nothing new in it."}{done.kept > 0 && ` ${plural(done.kept, "host")} you already had ${done.kept === 1 ? "was" : "were"} left alone.`}</p>
          {done.missingKeys.length > 0 && <p>{done.missingKeys.length === 1 ? "This key is" : "These keys are"} not on this {COMPUTER}, because a backup never holds keys: <strong>{list(done.missingKeys)}</strong>. Copy the files over yourself, or choose other keys for those hosts.</p>}
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title={`Restore ${name}`} onClose={onClose} busy={busy} footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!pass} onClick={go}>Restore</Button></>}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (pass && !busy) void go(); }}>
        <p className="field-wide muted">Hosts you already have are left as they are.</p>
        <Field label="Passphrase of the backup" error={error} wide>{(id, d) => <SecretInput id={id} describedBy={d} value={pass} onChange={(v) => { setPass(v); setError(null); }} autoFocus />}</Field>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

const STATE = { new: "New", changed: "Changed", imported: "Imported", ignored: "Not imported" };

function ConfigImport() {
  const config = useStore((s) => s.config);
  const watch = useStore((s) => s.snap!.settings.watchSshConfig);
  const [busy, setBusy] = useState(false);
  if (!config) return null;
  const fresh = config.items.filter((i) => i.state === "new" || i.state === "changed");
  const take = async (aliases: string[]) => {
    setBusy(true);
    const r = await attempt(ipc.call<number>("import_config", { aliases }));
    await refresh();
    if (r.ok) toast(`Imported ${plural(r.value, "entry", "entries")}.`);
    setBusy(false);
  };
  return (
    <>
      {!config.exists ? (
        <p className="muted">There is no config file yet, so there is nothing to import.</p>
      ) : (
        <>
          <p className="muted">Patchbay reads this file and never writes to it.</p>
          {config.problems.map((p) => <p key={p} className="warn">{p}</p>)}
          <ul className="config">
            {config.items.map((i) => (
              <li key={i.alias}>
                <span className="grow">
                  <strong>{i.alias}</strong>
                  <code>{i.username}@{i.hostname}{i.port === 22 ? "" : `:${i.port}`}</code>
                  {i.proxyJump.length > 0 && <small>Through {i.proxyJump.join(", ")}</small>}
                  {i.notes.map((n) => <small key={n}><Icon name="alert" size={12} /> {n}</small>)}
                </span>
                <span className={i.state === "new" || i.state === "changed" ? "tag" : "muted"}>{STATE[i.state]}</span>
                {i.state !== "imported" && <Button small disabled={busy} onClick={() => void take([i.alias])}>{i.state === "changed" ? "Update" : "Import"}</Button>}
                {i.state === "new" && <Button small tone="ghost" onClick={async () => { if ((await attempt(ipc.call("ignore_config", { aliases: [i.alias] }))).ok) await refresh(); }}>Ignore</Button>}
              </li>
            ))}
          </ul>
          {fresh.length > 1 && <Button busy={busy} icon="import" onClick={() => void take(fresh.map((i) => i.alias))}>Import all {fresh.length}</Button>}
        </>
      )}
      <Check checked={watch} onChange={(watchSshConfig) => saveSettings((x) => ({ ...x, watchSshConfig }))}>Tell me when this file has new entries</Check>
    </>
  );
}
