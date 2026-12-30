import { useState } from "react";
import { Icon } from "../components/Icon";
import { Jack } from "../components/Jack";
import { Button, Check, Field, Segmented } from "../components/ui";
import { plural } from "../lib/format";
import { ipc } from "../lib/ipc";
import { attempt, refresh, saveSettings, toast, useStore } from "../lib/store";
import type { TerminalSettings } from "../lib/types";
import { TERMINAL_THEMES } from "../terminal/themes";
import { terminalTheme } from "../terminal/sessions";
import { restoreKey } from "./Keys";

const FONTS = ["", "SF Mono", "Menlo", "Monaco", "JetBrains Mono", "Fira Code", "MesloLGS NF"];

export function Settings() {
  const snap = useStore((s) => s.snap)!;
  const s = snap.settings;
  const t = s.terminal;
  const edit = (c: Partial<TerminalSettings>) => saveSettings((x) => ({ ...x, terminal: { ...x.terminal, ...c } }));
  const colours = TERMINAL_THEMES[terminalTheme(t)];
  const hidden = snap.keys.filter((k) => k.hidden);
  const [custom, setCustom] = useState(!FONTS.includes(t.fontFamily));

  return (
    <div className="page settings">
      <header className="page-head" data-tauri-drag-region="deep"><h1>Settings</h1></header>

      <section>
        <h2>When you click a host</h2>
        <div className="choices" role="radiogroup" aria-label="Where connections open">
          {[{ id: "builtin", name: "Open it in Patchbay", note: "Uses saved passwords and passphrases, shows live status, and reconnects in place." }, ...snap.terminals.map((x) => ({ id: x.id, name: `Open it in ${x.name}`, note: "Runs ssh there. Saved passwords cannot be passed on, so you type them in that window." }))].map((o) => (
            <label key={o.id} className={s.openIn === o.id ? "on" : ""}>
              <input type="radio" name="open-in" checked={s.openIn === o.id} onChange={() => saveSettings((x) => ({ ...x, openIn: o.id }))} />
              <span><strong>{o.name}</strong><small>{o.note}</small></span>
            </label>
          ))}
        </div>
        <p className="muted">For a single connection, choose from the host’s own menu instead.</p>
      </section>

      <section>
        <h2>Appearance</h2>
        <Segmented label="Theme" value={s.theme} onChange={(theme) => saveSettings((x) => ({ ...x, theme }))} options={[{ value: "system", label: "Match system" }, { value: "light", label: "Light" }, { value: "dark", label: "Dark" }]} />
      </section>

      <section>
        <h2>Terminal</h2>
        <pre className="sample" style={{ background: colours.background, color: colours.foreground, fontFamily: `${t.fontFamily ? `"${t.fontFamily}", ` : ""}"Commit Mono", Menlo, monospace`, fontSize: t.fontSize, lineHeight: t.lineHeight }}>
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
          <Field label="Colours">{() => <Segmented label="Terminal colours" value={t.theme} onChange={(theme) => edit({ theme })} options={[{ value: "app", label: "Match app" }, { value: "dark", label: "Dark" }, { value: "light", label: "Light" }]} />}</Field>
        </div>
        <div className="checks">
          <Check checked={t.cursorBlink} onChange={(cursorBlink) => edit({ cursorBlink })}>Blink the cursor</Check>
          <Check checked={t.copyOnSelect} onChange={(copyOnSelect) => edit({ copyOnSelect })}>Copy text as soon as it is selected</Check>
          <Check checked={t.optionAsMeta} onChange={(optionAsMeta) => edit({ optionAsMeta })}>Use Option as the Meta key</Check>
          <Check checked={s.confirmClose} onChange={(confirmClose) => saveSettings((x) => ({ ...x, confirmClose }))}>Ask before closing a connected session</Check>
        </div>
      </section>

      <ConfigImport />

      {hidden.length > 0 && (
        <section>
          <h2>Removed keys</h2>
          <p className="muted">Taken out of Patchbay. Their files are still on this computer.</p>
          <ul className="pick-list">
            {hidden.map((k) => (
              <li key={k.id} className="pick-row"><Jack cord={k.cord} state="plug" /><span className="grow"><strong>{k.name}</strong><small>{k.fileName}</small></span><Button small onClick={() => void restoreKey(k.id)}>Bring back</Button></li>
            ))}
          </ul>
        </section>
      )}

      <section>
        <h2>Privacy</h2>
        <ul className="plain">
          <li>Private keys stay in their files and are only read to sign in.</li>
          <li>Passwords and passphrases you choose to save go to Keychain, never to Patchbay&rsquo;s own files.</li>
          <li>Trusted servers are kept in ~/.ssh/known_hosts, shared with ssh.</li>
          <li>Patchbay connects only to the servers you ask it to. It has no account, sync or analytics.</li>
        </ul>
        <p className="muted">Patchbay {snap.version}</p>
      </section>
    </div>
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
    <section>
      <h2>~/.ssh/config</h2>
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
                <span className={i.state === "new" || i.state === "changed" ? "tag tag-on" : "muted"}>{STATE[i.state]}</span>
                {i.state !== "imported" && <Button small disabled={busy} onClick={() => void take([i.alias])}>{i.state === "changed" ? "Update" : "Import"}</Button>}
                {i.state === "new" && <Button small tone="ghost" onClick={async () => { if ((await attempt(ipc.call("ignore_config", { aliases: [i.alias] }))).ok) await refresh(); }}>Ignore</Button>}
              </li>
            ))}
          </ul>
          {fresh.length > 1 && <Button busy={busy} icon="import" onClick={() => void take(fresh.map((i) => i.alias))}>Import all {fresh.length}</Button>}
        </>
      )}
      <Check checked={watch} onChange={(watchSshConfig) => saveSettings((x) => ({ ...x, watchSshConfig }))}>Tell me on the Overview when this file has new entries</Check>
    </section>
  );
}
