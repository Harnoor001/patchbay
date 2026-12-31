import { useEffect, useMemo, useRef, useState } from "react";
import { AUTH_LABEL, ENCRYPTION_LABEL, PROTOCOL_LABEL, USUAL_PORTS, address, allTags, isFtp, isSsh, portName, usualPort } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { COMPUTER, VAULT, baseName, isWindows } from "../lib/platform";
import { parsePasted } from "../lib/sshCommand";
import { refresh, set, toast, uid, useStore } from "../lib/store";
import type { AppError, AuthMethod, ConnectionInfo, Encryption, Host, Jump, Line, Profile, Protocol, Question, SerialPort, SessionEvent } from "../lib/types";
import { connectHost } from "../terminal/sessions";
import { PromptCard, stageSays } from "./Connecting";
import { Icon } from "./Icon";
import { Cursor } from "./Cursor";
import { ask } from "./Overlays";
import { Button, Dialog, Field, IconButton, MenuButton, SecretInput, Segmented, Check, cx } from "./ui";

const newProfile = (username: string, keyId: string | null): Profile => ({
  id: uid(), name: "Direct", protocol: "ssh", hostname: "", port: 22, username, auth: keyId ? "key" : "password", keyId, jumps: [], proxyCommand: "", hasSavedPassword: false, hasSavedSudo: false, lastAddress: null, users: [],
  advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm-256color", startupCommand: "", env: [], tmux: false, forwardAgent: false, forwardX11: false },
  line: { speed: 115_200, dataBits: 8, parity: "none", stopBits: 1, flow: "none" },
  encryption: "tls",
});

type Test = { state: "running"; id: string; stage: string; prompt: { id: string; question: Question } | null } | { state: "ok"; info: ConnectionInfo } | { state: "failed"; error: AppError };

export function HostSheet() {
  const sheet = useStore((s) => s.sheet);
  return sheet ? <Form key={sheet.host?.id ?? "new"} original={sheet.host} startOn={sheet.profileId} passwordsFirst={sheet.passwords} /> : null;
}

function Form({ original, startOn, passwordsFirst }: { original: Host | null; startOn?: string; passwordsFirst?: boolean }) {
  const snap = useStore((s) => s.snap)!;
  const keys = snap.keys.filter((k) => !k.hidden);
  const [host, setHost] = useState<Host>(() => {
    if (original) return structuredClone(original);
    const first = newProfile("", keys.find((k) => k.hasPrivate)?.id ?? null);
    return {
      id: "", name: "", description: "", notes: "", tags: [], workspaceId: null, pinned: false, profiles: [first], defaultProfileId: first.id,
      createdAt: 0, updatedAt: 0, lastConnectedAt: null, lastResult: null, configOrigin: null,
    };
  });
  const [on, setOn] = useState(startOn ?? host.defaultProfileId);
  const [passwords, setPasswords] = useState<Record<string, string>>({});
  const [sudo, setSudo] = useState<Record<string, string>>({});
  const [tag, setTag] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const [test, setTest] = useState<Test | null>(null);
  // Settings that change how it connects should not be out of sight.
  const [more, setMore] = useState(() => !!passwordsFirst || !!original?.profiles.some((x) => x.proxyCommand));
  const before = useRef(JSON.stringify(host));
  /** An address and the path of a port are different things, so each waits while the other is shown. */
  const aside = useRef<Record<string, string>>({});
  const p = host.profiles.find((x) => x.id === on) ?? host.profiles[0];
  const suggestions = useMemo(() => allTags(snap.hosts).filter((t) => !host.tags.includes(t)), [snap.hosts, host.tags]);
  const dirty = JSON.stringify(host) !== before.current || Object.keys(passwords).length > 0 || Object.keys(sudo).length > 0;

  const edit = (c: Partial<Host>) => setHost((h) => ({ ...h, ...c }));
  const editProfile = (c: Partial<Profile>) => {
    setTest(null);
    setError(null);
    setHost((h) => ({ ...h, profiles: h.profiles.map((x) => (x.id === p.id ? { ...x, ...c } : x)) }));
  };
  const editAdvanced = (c: Partial<Profile["advanced"]>) => editProfile({ advanced: { ...p.advanced, ...c } });
  const editLine = (c: Partial<Line>) => editProfile({ line: { ...p.line, ...c } });
  const speak = (protocol: Protocol) => {
    const slot = (x: Protocol) => `${p.id} ${x === "serial"}`;
    const other = slot(protocol) !== slot(p.protocol);
    if (other) aside.current[slot(p.protocol)] = p.hostname;
    editProfile({
      protocol,
      ...(other && { hostname: aside.current[slot(protocol)] ?? "" }),
      ...(protocol !== "serial" && USUAL_PORTS.includes(p.port) && { port: usualPort({ protocol, encryption: p.encryption }) }),
    });
  };
  const encrypt = (encryption: Encryption) =>
    editProfile({ encryption, ...(USUAL_PORTS.includes(p.port) && { port: usualPort({ protocol: p.protocol, encryption }) }) });

  const stop = () => {
    if (test?.state === "running") void ipc.call("close_session", { id: test.id }).catch(() => {});
  };
  const close = () => {
    const go = () => {
      stop();
      set({ sheet: null });
    };
    if (!dirty) return go();
    ask({ title: "Discard your changes?", body: <p>What you entered for {host.name || "this host"} has not been saved.</p>, action: "Discard changes", danger: true, run: go });
  };

  const pasted = (text: string) => {
    const x = parsePasted(text);
    if (!x) return editProfile({ hostname: text });
    // Only a whole command says which of the two is meant.
    const protocol = x.protocol ?? (/^ssh(\s|:)/.test(text.trim()) ? "ssh" : p.protocol);
    const encryption = x.encryption ?? p.encryption;
    const usual = usualPort({ protocol, encryption });
    // Without a port in it, `ada@example.edu` is taken for SSH.
    const port = x.port === 22 && protocol !== "ssh" && !text.includes(":22") ? usual : (x.port ?? (protocol !== p.protocol ? usual : undefined));
    if (x.password) setPasswords((o) => ({ ...o, [p.id]: x.password! }));
    const key = x.identityFile && keys.find((k) => k.privatePath && baseName(k.privatePath) === baseName(x.identityFile!));
    editProfile({
      protocol,
      encryption,
      hostname: x.hostname ?? "",
      ...(x.username && { username: x.username }),
      ...(port && { port }),
      ...(key && { auth: "key" as const, keyId: key.id }),
      ...(x.jumps?.length && { jumps: x.jumps.map((j): Jump => ({ kind: "address", ...j })) }),
    });
  };

  const addTag = (raw: string) => {
    const t = raw.trim().replace(/^#/, "");
    if (t && !host.tags.some((x) => x.toLowerCase() === t.toLowerCase())) edit({ tags: [...host.tags, t] });
    setTag("");
  };

  const save = async (connect: boolean) => {
    setBusy(true);
    setError(null);
    try {
      const draft = { ...host, name: host.name.trim() || portName(p.hostname), tags: tag.trim() ? [...host.tags, tag.trim()] : host.tags };
      const saved = await ipc.call<Host>("save_host", { host: draft, passwords, sudo });
      await refresh();
      stop();
      set({ sheet: null });
      toast(original ? `Saved ${saved.name}.` : `Added ${saved.name}.`);
      if (connect) void connectHost(saved.id, { profileId: p.id });
    } catch (e) {
      setError(asError(e));
      setBusy(false);
    }
  };

  const runTest = async () => {
    const id = uid();
    setError(null);
    setTest({ state: "running", id, stage: stageSays("resolving", false), prompt: null });
    const mine = (f: (t: Extract<Test, { state: "running" }>) => Test) => setTest((t) => (t?.state === "running" && t.id === id ? f(t) : t));
    const onEvent = (e: SessionEvent) => {
      if (e.type === "stage") mine((t) => ({ ...t, stage: `${stageSays(e.stage, isFtp(p))}${e.hops > 1 ? `, ${e.label}` : ""}` }));
      if (e.type === "prompt") mine((t) => ({ ...t, prompt: e }));
      if (e.type === "promptClosed") mine((t) => ({ ...t, prompt: null }));
    };
    try {
      const info = await ipc.testConnection({ sessionId: id, profile: p, hostId: original?.id ?? null, password: passwords[p.id] || null }, onEvent);
      mine(() => ({ state: "ok", info }));
    } catch (e) {
      const error = asError(e);
      mine(() => ({ state: "failed", error }));
      if (error.code === "cancelled") setTest(null);
    }
  };

  const addProfile = (from: Profile) => {
    const n = { ...structuredClone(from), id: uid(), name: `Profile ${host.profiles.length + 1}`, hasSavedPassword: false, hasSavedSudo: false, users: [] };
    edit({ profiles: [...host.profiles, n] });
    setOn(n.id);
    setTest(null);
  };

  const key = keys.find((k) => k.id === p.keyId);
  const others = snap.hosts.filter((h) => h.id !== host.id && h.profiles.some(isSsh));
  const ssh = isSsh(p);
  const ftp = isFtp(p);
  const guest = ftp && !p.username.trim();
  const addressReady = p.hostname.trim() && (!ssh || (p.username.trim() && (p.auth !== "key" || p.keyId)));

  const forget = <T extends Record<string, string>>(o: T, v: string) => {
    const n = { ...o, [p.id]: v };
    if (!v) delete n[p.id];
    return n;
  };
  const sudoField = (
    <Field label="Password for sudo" hint={sudo[p.id] ? `Will be saved in ${VAULT}.` : p.hasSavedSudo ? `Saved in ${VAULT}. Type a new one to replace it.` : "Only if sudo wants another one than the password above."} wide>
      {(id, d) => (
        <div className="row nowrap">
          <SecretInput id={id} describedBy={d} value={sudo[p.id] ?? ""} placeholder={p.hasSavedSudo && sudo[p.id] === undefined ? "Saved" : "Same as the password"} onChange={(v) => setSudo((o) => forget(o, v))} />
          {p.hasSavedSudo && <Button onClick={() => { setSudo((o) => ({ ...o, [p.id]: "" })); editProfile({ hasSavedSudo: false }); }}>Forget</Button>}
        </div>
      )}
    </Field>
  );
  const passwordField = (
    <Field label="Password" hint={passwords[p.id] ? `Will be saved in ${VAULT}.` : p.hasSavedPassword ? `A password is saved in ${VAULT}. Type a new one to replace it.` : ftp ? "Leave empty to be asked each time." : !ssh ? `Optional. One click enters it where the ${p.protocol === "serial" ? "equipment" : "server"} asks.` : p.auth === "password" ? "Leave empty to be asked each time." : "Optional. One click enters it where sudo asks. Also used to sign in if the key is not accepted."} wide>
      {(id, d) => (
        <div className="row nowrap">
          <SecretInput id={id} describedBy={d} value={passwords[p.id] ?? ""} placeholder={p.hasSavedPassword && passwords[p.id] === undefined ? "Saved" : ""} onChange={(v) => { setTest(null); setPasswords((o) => forget(o, v)); }} />
          {p.hasSavedPassword && (
            <Button onClick={() => { setPasswords((o) => ({ ...o, [p.id]: "" })); editProfile({ hasSavedPassword: false }); }}>Forget</Button>
          )}
        </div>
      )}
    </Field>
  );

  return (
    <Dialog
      side
      title={original ? `Edit ${original.name}` : "New host"}
      onClose={close}
      busy={busy}
      footer={
        <>
          <Button icon="probe" disabled={!addressReady || test?.state === "running"} busy={test?.state === "running"} onClick={runTest}>Test connection</Button>
          <span className="grow" />
          <Button onClick={() => void save(false)} disabled={!addressReady} busy={busy}>Save</Button>
          <Button tone="primary" onClick={() => void save(true)} disabled={!addressReady || busy}>Save and connect</Button>
        </>
      }
    >
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (addressReady) void save(false); }}>
        <Field label="Name" wide>{(id) => <input id={id} className="input" autoFocus value={host.name} maxLength={80} placeholder={p.hostname || "DGX H100"} onChange={(e) => edit({ name: e.target.value })} />}</Field>
        <Field label="Description" wide>{(id) => <input id={id} className="input" value={host.description} maxLength={300} placeholder="Research server" onChange={(e) => edit({ description: e.target.value })} />}</Field>

        <fieldset className="profile field-wide">
          <legend>Connection</legend>
          <div className="profile-tabs">
            {host.profiles.map((x) => (
              <button key={x.id} type="button" aria-pressed={x.id === p.id} onClick={() => { setOn(x.id); setTest(null); }}>
                {x.name || "Unnamed"}{host.profiles.length > 1 && x.id === host.defaultProfileId && <small>Default</small>}
              </button>
            ))}
            <Button small tone="ghost" icon="plus" onClick={() => addProfile(p)}>Add profile</Button>
          </div>
          <div className="form">
            {host.profiles.length > 1 && (
              <div className="profile-name field-wide">
                <Field label="Profile name">{(id) => <input id={id} className="input" value={p.name} maxLength={60} placeholder="Through the bastion" onChange={(e) => editProfile({ name: e.target.value })} />}</Field>
                <MenuButton
                  className="icon-btn"
                  label="Profile options"
                  right
                  items={() => [
                    { label: "Make this the default", icon: "check", disabled: p.id === host.defaultProfileId, run: () => edit({ defaultProfileId: p.id }) },
                    {
                      label: "Remove profile", icon: "trash", danger: true,
                      run: () => {
                        const rest = host.profiles.filter((x) => x.id !== p.id);
                        edit({ profiles: rest, defaultProfileId: p.id === host.defaultProfileId ? rest[0].id : host.defaultProfileId });
                        setOn(rest[0].id);
                      },
                    },
                  ]}
                />
              </div>
            )}
            <Field label="Connect with" wide>
              {() => <Segmented label="Connect with" value={p.protocol} onChange={speak} options={(Object.keys(PROTOCOL_LABEL) as Protocol[]).map((x) => ({ value: x, label: PROTOCOL_LABEL[x] }))} />}
            </Field>
            {p.protocol === "telnet" && <p className="field-wide aside">Nothing is encrypted with Telnet. Anyone on the way can read what you type, passwords too. Use it on a network you trust, or through a jump host.</p>}
            {ftp && (
              <Field label="Encryption" hint={p.encryption === "tls" ? "The server is asked to encrypt before anything else is sent. If it cannot, Patchbay does not go on." : p.encryption === "fromTheStart" ? "For older servers that expect it at once, mostly on port 990." : undefined} wide>
                {() => <Segmented label="Encryption" value={p.encryption} onChange={encrypt} options={(Object.keys(ENCRYPTION_LABEL) as Encryption[]).map((x) => ({ value: x, label: ENCRYPTION_LABEL[x] }))} />}
              </Field>
            )}
            {ftp && p.encryption === "off" && <p className="field-wide aside">Anyone on the way can read your files and your password. Use it on a network you trust, or through a jump host.</p>}
            {p.protocol === "serial" && (
              <>
                <PortPicker value={p.hostname} onChange={(hostname) => editProfile({ hostname })} />
                <Field label="Speed" hint="In baud, as the equipment expects it. 9600 and 115200 are the usual ones." wide>
                  {(id, d) => (
                    <>
                      <input id={id} aria-describedby={d} className="input mono" inputMode="numeric" list={`${id}-all`} value={p.line.speed || ""} onChange={(e) => editLine({ speed: Math.min(4_000_000, Number(e.target.value.replace(/\D/g, "")) || 0) })} />
                      <datalist id={`${id}-all`}>{SPEEDS.map((x) => <option key={x} value={x} />)}</datalist>
                    </>
                  )}
                </Field>
              </>
            )}
            {p.protocol !== "serial" && <div className="address field-wide">
              <Field label="Address">
                {(id) => <input id={id} className="input mono" value={p.hostname} placeholder="dgx.example.edu" spellCheck={false} autoCapitalize="off" autoCorrect="off" onChange={(e) => editProfile({ hostname: e.target.value })} onPaste={(e) => { const t = e.clipboardData.getData("text"); if (parsePasted(t)) { e.preventDefault(); pasted(t); } }} onBlur={(e) => parsePasted(e.target.value) && pasted(e.target.value)} />}
              </Field>
              <Field label="Port">
                {(id) => <input id={id} className="input mono" inputMode="numeric" value={p.port || ""} onChange={(e) => editProfile({ port: Math.min(65535, Number(e.target.value.replace(/\D/g, "")) || 0) })} />}
              </Field>
            </div>}
            {p.protocol !== "serial" && <Field label="Username" hint={ssh ? undefined : ftp ? "Leave empty to sign in as a guest, where the server allows it." : "Optional. Some servers ask for it anyway."} wide>{(id, d) => <input id={id} aria-describedby={d} className="input mono" value={p.username} placeholder={ssh ? snap.localUser : ""} spellCheck={false} autoCapitalize="off" autoCorrect="off" onChange={(e) => editProfile({ username: e.target.value })} />}</Field>}
            {ssh && <Field label="Sign in with" wide>
              {() => <Segmented label="Sign in with" value={p.auth} onChange={(auth: AuthMethod) => editProfile({ auth, keyId: auth === "key" ? (p.keyId ?? keys[0]?.id ?? null) : p.keyId })} options={(Object.keys(AUTH_LABEL) as AuthMethod[]).map((a) => ({ value: a, label: AUTH_LABEL[a] }))} />}
            </Field>}
            {ssh && p.auth === "key" && (
              <Field label="Key" hint={key && !key.hasPrivate ? "The private half of this key is not on this computer." : key?.description} wide>
                {(id, d) => (
                  <div className="with-cursor">
                    <Cursor cord={key?.cord} state={key ? "live" : "idle"} />
                    <select id={id} aria-describedby={d} className="input" value={p.keyId ?? ""} onChange={(e) => editProfile({ keyId: e.target.value || null })}>
                      {!key && <option value="">Choose a key</option>}
                      {keys.map((k) => <option key={k.id} value={k.id}>{k.name}{k.fileName !== k.name ? ` (${k.fileName})` : ""}</option>)}
                    </select>
                  </div>
                )}
              </Field>
            )}
            {ssh && p.auth === "agent" && <p className="field-wide muted">{snap.agentRunning ? "Offers the keys your SSH agent is holding, such as those from a password manager." : "No SSH agent is running right now."}</p>}
            {(ssh ? p.auth === "password" : !guest) && passwordField}
            {p.protocol !== "serial" && (!ssh || !p.proxyCommand) && <Jumps p={p} others={others} onChange={(jumps) => editProfile({ jumps })} />}
            {ssh && <div className="field-wide checks">
              <Check checked={p.advanced.tmux} onChange={(tmux) => editAdvanced({ tmux })}>
                Keep programs running when I disconnect
                <small>Each terminal stays open in tmux on the server, and is there again next time.</small>
              </Check>
            </div>}
            <div className="field-wide">
              <button type="button" className="disclosure" aria-expanded={more} onClick={() => setMore(!more)}><Icon name={more ? "down" : "right"} size={14} /> Advanced</button>
            </div>
            {more && p.protocol === "serial" && <LineFields line={p.line} onChange={editLine} />}
            {more && (ftp || p.protocol === "telnet") && (
              <>
                <Field label="Give up connecting after (seconds)" wide>{(id) => <input id={id} type="number" min={3} max={120} className="input" value={p.advanced.connectTimeoutSecs} onChange={(e) => editAdvanced({ connectTimeoutSecs: Number(e.target.value) })} />}</Field>
                {!ftp && <Field label="Terminal type" wide>{(id) => <input id={id} className="input mono" value={p.advanced.term} spellCheck={false} onChange={(e) => editAdvanced({ term: e.target.value })} />}</Field>}
              </>
            )}
            {more && ssh && (
              <>
                {p.auth !== "password" && passwordField}
                {sudoField}
                <Field label="Run after connecting" hint="Typed into the shell for you, for example: cd /data && ls" wide>{(id, d) => <input id={id} aria-describedby={d} className="input mono" value={p.advanced.startupCommand} spellCheck={false} onChange={(e) => editAdvanced({ startupCommand: e.target.value })} />}</Field>
                <Field label="Give up connecting after (seconds)">{(id) => <input id={id} type="number" min={3} max={120} className="input" value={p.advanced.connectTimeoutSecs} onChange={(e) => editAdvanced({ connectTimeoutSecs: Number(e.target.value) })} />}</Field>
                <Field label="Keep-alive every (seconds)" hint="0 turns it off">{(id, d) => <input id={id} aria-describedby={d} type="number" min={0} max={3600} className="input" value={p.advanced.keepaliveSecs} onChange={(e) => editAdvanced({ keepaliveSecs: Number(e.target.value) })} />}</Field>
                <div className="field-wide checks">
                  <Check checked={p.advanced.forwardAgent} onChange={(forwardAgent) => editAdvanced({ forwardAgent })}>
                    Lend my SSH agent to this server
                    <small>Lets you go on to other servers from there. Anyone in charge of this server could use your keys while you are connected, so switch it on only where you trust them.</small>
                  </Check>
                  <Check checked={p.advanced.forwardX11} onChange={(forwardX11) => editAdvanced({ forwardX11 })}>
                    Show windows of programs on this server
                    <small>Plots, editors and other X11 programs open here, with {isWindows ? "an X server such as the free VcXsrv running on this PC" : "the free XQuartz app"}. A program on the server can also see and use your other {isWindows ? "windows there" : "XQuartz windows"} while you are connected.</small>
                  </Check>
                </div>
                {!p.jumps.length && (
                  <Field label="Proxy command" hint={`Runs on this ${COMPUTER} to reach the server, such as cloudflared. You are asked before it runs the first time. %h and %p stand for the address and port.`} wide>
                    {(id, d) => <input id={id} aria-describedby={d} className="input mono" value={p.proxyCommand} placeholder="cloudflared access ssh --hostname %h" spellCheck={false} onChange={(e) => editProfile({ proxyCommand: e.target.value })} />}
                  </Field>
                )}
                <Field label="Terminal type" wide>{(id) => <input id={id} className="input mono" value={p.advanced.term} spellCheck={false} onChange={(e) => editAdvanced({ term: e.target.value })} />}</Field>
                <div className="field field-wide">
                  <span className="label">Environment variables</span>
                  {p.advanced.env.map((v, i) => (
                    <div key={i} className="row nowrap">
                      <input className="input mono" aria-label="Variable name" placeholder="NAME" value={v.name} spellCheck={false} onChange={(e) => editAdvanced({ env: p.advanced.env.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })} />
                      <input className="input mono" aria-label="Variable value" placeholder="value" value={v.value} spellCheck={false} onChange={(e) => editAdvanced({ env: p.advanced.env.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)) })} />
                      <IconButton icon="close" label="Remove variable" onClick={() => editAdvanced({ env: p.advanced.env.filter((_, j) => j !== i) })} />
                    </div>
                  ))}
                  <Button small tone="ghost" icon="plus" onClick={() => editAdvanced({ env: [...p.advanced.env, { name: "", value: "" }] })}>Add variable</Button>
                  <p className="field-note">Servers accept only the names in their AcceptEnv setting.</p>
                </div>
              </>
            )}
          </div>
          {test && <TestResult test={test} p={p} onStop={stop} />}
        </fieldset>

        {error && <div className="failure field-wide" role="alert"><h3>{error.message}</h3>{error.hint && <p>{error.hint}</p>}</div>}

        <Field label="Tags" wide>
          {(id) => (
            <div className="tag-box">
              {host.tags.map((t) => <span key={t} className="tag">{t}<button type="button" aria-label={`Remove tag ${t}`} onClick={() => edit({ tags: host.tags.filter((x) => x !== t) })}><Icon name="close" size={11} /></button></span>)}
              <input
                id={id}
                list={`${id}-all`}
                value={tag}
                maxLength={40}
                placeholder={host.tags.length ? "" : "gpu, research"}
                onChange={(e) => (e.target.value.endsWith(",") ? addTag(e.target.value.slice(0, -1)) : setTag(e.target.value))}
                onBlur={() => addTag(tag)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && tag.trim()) { e.preventDefault(); addTag(tag); }
                  if (e.key === "Backspace" && !tag && host.tags.length) edit({ tags: host.tags.slice(0, -1) });
                }}
              />
              <datalist id={`${id}-all`}>{suggestions.map((t) => <option key={t} value={t} />)}</datalist>
            </div>
          )}
        </Field>
        {snap.workspaces.length > 0 && (
          <Field label="Workspace" wide>
            {(id) => <select id={id} className="input" value={host.workspaceId ?? ""} onChange={(e) => edit({ workspaceId: e.target.value || null })}><option value="">None</option>{snap.workspaces.map((w) => <option key={w.id} value={w.id}>{w.name}</option>)}</select>}
          </Field>
        )}
        <Field label="Notes" wide>{(id) => <textarea id={id} className="input" rows={4} value={host.notes} placeholder="Queue rules, data paths, who to ask" onChange={(e) => edit({ notes: e.target.value })} />}</Field>
        {host.configOrigin && <p className="field-wide muted">Imported from the entry {host.configOrigin.alias} in ~/.ssh/config. Changes here do not change that file.</p>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

const SPEEDS = [9600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 921_600];

/** The serial ports of this computer. One that is plugged in while this is open appears by itself. */
function PortPicker({ value, onChange }: { value: string; onChange: (path: string) => void }) {
  const [ports, setPorts] = useState<SerialPort[] | null>(null);
  const [typing, setTyping] = useState(false);
  const now = useRef({ value, onChange });
  now.current = { value, onChange };
  useEffect(() => {
    let gone = false;
    const look = async () => {
      const all = await ipc.call<SerialPort[]>("serial_ports").catch(() => []);
      if (gone) return;
      setPorts(all);
      // The only adapter there is must be the one that is meant.
      const usb = all.filter((x) => x.name);
      if (!now.current.value && usb.length === 1) now.current.onChange(usb[0].path);
    };
    void look();
    const t = setInterval(look, 2000);
    return () => {
      gone = true;
      clearInterval(t);
    };
  }, []);
  const there = ports?.some((x) => x.path === value);
  const usb = ports?.some((x) => x.name);
  if (typing) {
    return (
      <Field label="Port" hint={isWindows ? "Its name in Device Manager, such as COM3." : "Its path on this Mac, such as /dev/cu.usbserial-110."} wide>
        {(id, d) => (
          <div className="row nowrap">
            <input id={id} aria-describedby={d} className="input mono" autoFocus value={value} placeholder={isWindows ? "COM3" : "/dev/cu.usbserial-110"} spellCheck={false} autoCapitalize="off" autoCorrect="off" onChange={(e) => onChange(e.target.value)} />
            <Button onClick={() => setTyping(false)}>Show the list</Button>
          </div>
        )}
      </Field>
    );
  }
  return (
    <Field label="Port" hint={ports && !usb ? "No USB adapter is plugged in. It appears here as soon as you plug one in." : undefined} wide>
      {(id, d) => (
        <select id={id} aria-describedby={d} className="input" value={value} onChange={(e) => (e.target.value === "type" ? setTyping(true) : onChange(e.target.value))}>
          {!value && <option value="">Choose a port</option>}
          {value && !there && <option value={value}>{portName(value)}{ports ? " (not plugged in)" : ""}</option>}
          {ports?.map((x) => <option key={x.path} value={x.path}>{x.name ? `${x.name} (${portName(x.path)})` : portName(x.path)}</option>)}
          <option value="type">{"Another port\u2026"}</option>
        </select>
      )}
    </Field>
  );
}

function LineFields({ line, onChange }: { line: Line; onChange: (c: Partial<Line>) => void }) {
  return (
    <>
      <Field label="Data bits">{(id) => <select id={id} className="input" value={line.dataBits} onChange={(e) => onChange({ dataBits: Number(e.target.value) })}>{[8, 7, 6, 5].map((n) => <option key={n}>{n}</option>)}</select>}</Field>
      <Field label="Stop bits">{(id) => <select id={id} className="input" value={line.stopBits} onChange={(e) => onChange({ stopBits: Number(e.target.value) })}>{[1, 2].map((n) => <option key={n}>{n}</option>)}</select>}</Field>
      <Field label="Parity">{(id) => <select id={id} className="input" value={line.parity} onChange={(e) => onChange({ parity: e.target.value as Line["parity"] })}><option value="none">None</option><option value="even">Even</option><option value="odd">Odd</option></select>}</Field>
      <Field label="Flow control">{(id) => <select id={id} className="input" value={line.flow} onChange={(e) => onChange({ flow: e.target.value as Line["flow"] })}><option value="none">None</option><option value="software">Software (XON/XOFF)</option><option value="hardware">Hardware (RTS/CTS)</option></select>}</Field>
    </>
  );
}

function Jumps({ p, others, onChange }: { p: Profile; others: Host[]; onChange: (j: Jump[]) => void }) {
  const [typing, setTyping] = useState<string | null>(null);
  const name = (j: Jump) => (j.kind === "host" ? (others.find((h) => h.id === j.hostId)?.name ?? "Deleted host") : `${j.username ? `${j.username}@` : ""}${j.hostname}${j.port === 22 ? "" : `:${j.port}`}`);
  const add = () => {
    const x = typing && parsePasted(typing.includes("@") || typing.includes(":") ? typing : `x@${typing}`);
    if (x && x.hostname) onChange([...p.jumps, { kind: "address", hostname: x.hostname, port: x.port ?? 22, username: typing!.includes("@") ? (x.username ?? null) : null }]);
    setTyping(null);
  };
  return (
    <div className="field field-wide">
      <span className="label">Jump hosts</span>
      {p.jumps.length > 0 && (
        <ol className="jumps">
          {p.jumps.map((j, i) => (
            <li key={i}>{name(j)}<IconButton icon="close" size={13} label={`Remove ${name(j)}`} onClick={() => onChange(p.jumps.filter((_, x) => x !== i))} /></li>
          ))}
        </ol>
      )}
      {typing === null ? (
        <MenuButton
          className="btn btn-ghost btn-small"
          label="Add a jump host"
          items={() => [
            ...(others.length ? [{ heading: "Pass through" }, ...others.map((h) => ({ label: h.name, note: address(h.profiles.find(isSsh)!), run: () => onChange([...p.jumps, { kind: "host" as const, hostId: h.id, profileId: null }]) })), "line" as const] : []),
            { label: "Another address\u2026", icon: "edit" as const, run: () => setTyping("") },
          ]}
        >
          <Icon name="plus" size={14} /> Add a jump host
        </MenuButton>
      ) : (
        <div className="row nowrap">
          <input className="input mono" autoFocus aria-label="Jump host address" placeholder="user@bastion.example.edu" value={typing} onChange={(e) => setTyping(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); add(); } if (e.key === "Escape") { e.stopPropagation(); setTyping(null); } }} />
          <Button onClick={add} disabled={!typing.trim()}>Add</Button>
        </div>
      )}
      {!p.jumps.length && typing === null && <p className="field-note">For machines you can only reach through another one.</p>}
    </div>
  );
}

function TestResult({ test, p, onStop }: { test: Test; p: Profile; onStop: () => void }) {
  const keys = useStore((s) => s.snap!.keys);
  if (test.state === "running") {
    return test.prompt ? (
      <PromptCard key={test.prompt.id} id={test.prompt.id} q={test.prompt.question} keys={keys} />
    ) : (
      <div className="test" role="status"><span className="spinner" /> <span className="grow">{test.stage}</span><Button small onClick={onStop}>Stop</Button></div>
    );
  }
  if (test.state === "failed") return <div className="failure" role="alert"><h3>{test.error.message}</h3>{test.error.hint && <p>{test.error.hint}</p>}</div>;
  const guest = isFtp(p) && !p.username.trim();
  const says = guest ? "It works. Signed in as a guest." : isSsh(p) || isFtp(p) ? `It works. Signed in with ${test.info.signedInWith}.` : p.protocol === "telnet" ? "It answers." : "The port can be opened.";
  return (
    <div className={cx("test", "test-ok")} role="status">
      <Icon name="check" />
      <div className="grow"><strong>{says}</strong><small>{isFtp(p) ? test.info.cipher || "Not encrypted" : test.info.serverVersion.replace(/^SSH-2.0-/, "")}</small></div>
    </div>
  );
}

