import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { CORD_NAMES, Cable, Jack, cordColor } from "../components/Jack";
import { ask } from "../components/Overlays";
import { Button, Check, CopyButton, Dialog, Field, MenuButton, SecretInput, Segmented, cx } from "../components/ui";
import { date, list, plural } from "../lib/format";
import { byUse, hostsUsing } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { advice } from "../lib/keyAdvice";
import { REVEAL, VAULT, baseName } from "../lib/platform";
import { attempt, get, refresh, set, tidy, toast, useStore } from "../lib/store";
import type { ImportCandidate, Key } from "../lib/types";

export const keyType = (k: { algorithm: string | null; bits: number | null }) =>
  k.algorithm ? (k.algorithm === "Ed25519" || !k.bits ? k.algorithm : `${k.algorithm} ${k.bits}`) : "Unknown type";

/** Starts an import, whether the file was chosen or dropped on the window. */
export function offerImport(c: ImportCandidate) {
  const known = get().snap?.keys.find((k) => k.id === c.alreadyKnown && !k.hidden);
  set({ view: "keys", selectedKey: known?.id ?? get().selectedKey, importing: known ? null : c });
  if (known) toast(`That key is already here as ${known.name}.`);
}

/** What is wrong with a key, most serious first. */
function problems(k: Key): string[] {
  const out: string[] = [];
  if (k.privatePath && !k.hasPrivate) out.push("Private file missing");
  else if (!k.hasPrivate) out.push("Public half only");
  if (k.tooOpen) out.push("Readable by others");
  const a = advice(k);
  if (a?.weak) out.push(a.short);
  if (k.mismatched) out.push("Halves do not match");
  if (k.hasPrivate && !k.hasPublic) out.push("No .pub file");
  return out;
}

export function Keys() {
  const snap = useStore((s) => s.snap)!;
  const selected = useStore((s) => s.selectedKey);
  const dialog = useStore((s) => s.keyDialog);
  const candidate = useStore((s) => s.importing);
  const keys = snap.keys.filter((k) => !k.hidden).sort((a, b) => hostsUsing(b.id, snap.hosts).length - hostsUsing(a.id, snap.hosts).length || a.name.localeCompare(b.name));
  const current = keys.find((k) => k.id === selected) ?? keys[0];

  const pick = async () => {
    const r = await attempt(ipc.call<ImportCandidate | null>("pick_import"));
    if (r.ok && r.value) offerImport(r.value);
  };

  return (
    <div className="page keys">
      <header className="page-head" data-tauri-drag-region="deep">
        <h1>SSH keys</h1>
        <div className="row">
          <Button icon="import" onClick={pick}>Import a key</Button>
          <Button tone="primary" icon="plus" onClick={() => set({ keyDialog: "generate" })}>Generate a key</Button>
        </div>
      </header>
      {!keys.length ? (
        <div className="empty">
          <h2>No keys found in {tidy(snap.sshDir)}</h2>
          <p>Generate a new one, or import a key file from somewhere else on this computer.</p>
          <div className="row">
            <Button tone="primary" icon="plus" onClick={() => set({ keyDialog: "generate" })}>Generate a key</Button>
            <Button icon="import" onClick={pick}>Import a key</Button>
          </div>
        </div>
      ) : (
        <div className="split">
          <ul className="key-list" aria-label="Keys">
            {keys.map((k) => {
              const n = hostsUsing(k.id, snap.hosts).length;
              const bad = problems(k)[0];
              return (
                <li key={k.id}>
                  <button type="button" aria-current={k.id === current?.id || undefined} onClick={() => set({ selectedKey: k.id })}>
                    <Jack cord={k.cord} state="plug" />
                    <span className="grow">
                      <strong>{k.name}</strong>
                      <small>{k.description || keyType(k)}</small>
                    </span>
                    {bad ? <small className="warn">{bad}</small> : <small>{n ? plural(n, "host") : "Unused"}</small>}
                  </button>
                </li>
              );
            })}
          </ul>
          {current && <Detail key={current.id} k={current} />}
        </div>
      )}
      {dialog === "generate" && <Generate />}
      {candidate && <Import c={candidate} onClose={() => set({ importing: null })} />}
    </div>
  );
}

function Detail({ k }: { k: Key }) {
  const snap = useStore((s) => s.snap)!;
  const [name, setName] = useState(k.name);
  const [description, setDescription] = useState(k.description);
  const [pub, setPub] = useState<{ line: string; block: string } | null>(null);
  const [form, setForm] = useState<"line" | "block">("line");
  const [unlock, setUnlock] = useState<"agent" | "public" | null>(null);
  const used = hostsUsing(k.id, snap.hosts);
  const old = advice(k);
  const dirty = name !== k.name || description !== k.description;

  useEffect(() => {
    let on = true;
    ipc.call<{ line: string; block: string }>("public_key", { id: k.id }).then((p) => on && setPub(p), () => on && setPub(null));
    return () => void (on = false);
  }, [k]);

  const edit = async (change: Partial<{ name: string; description: string; cord: number }>) => {
    if ((await attempt(ipc.call("edit_key", { id: k.id, name, description, cord: k.cord, ...change }))).ok) await refresh();
  };
  const act = async (call: string, done?: string) => {
    const r = await attempt(ipc.call(call, { id: k.id }));
    if (r.ok) {
      await refresh();
      if (done) toast(done);
    }
    return r.ok;
  };
  const withPassphrase = async (what: "agent" | "public") => {
    const call = what === "agent" ? "add_to_agent" : "create_public_file";
    try {
      await ipc.call(call, { id: k.id });
      await refresh();
      toast(what === "agent" ? `${k.name} is loaded in the SSH agent.` : "Created the .pub file.");
    } catch (e) {
      if (asError(e).code === "keyEncrypted") setUnlock(what);
      else void attempt(Promise.reject(e));
    }
  };

  return (
    <article className="key-detail">
      <div className="key-title plate">
        <svg className="key-art" viewBox="0 0 300 120" preserveAspectRatio="xMaxYMid slice" aria-hidden>
          {used.length > 0 && <Cable className="live" style={{ color: cordColor(k.cord) }} d="M238 50C240 116 128 58 52 132" />}
        </svg>
        <Jack size={44} cord={k.cord} state={used.length ? "plug" : "idle"} />
        <input className="title-input" aria-label="Key name" value={name} maxLength={80} onChange={(e) => setName(e.target.value)} onBlur={() => dirty && name.trim() && void edit({})} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
        <input className="description-input" aria-label="Description" placeholder="Add a description, such as Lab H100" value={description} maxLength={300} onChange={(e) => setDescription(e.target.value)} onBlur={() => dirty && name.trim() && void edit({})} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
      </div>

      {old && (
        <div className={cx("notice", old.weak && "notice-warn")}>
          <Icon name={old.weak ? "warn" : "alert"} />
          <p>{old.long}</p>
          {used.length > 0 && <button type="button" className="link" onClick={() => set({ replacing: k.id })}>Replace it</button>}
        </div>
      )}

      <dl className="facts">
        <div><dt>File</dt><dd><code>{tidy(k.privatePath ?? k.publicPath)}</code></dd></div>
        <div><dt>Type</dt><dd>{keyType(k)}</dd></div>
        <div><dt>{k.origin === "imported" ? "Imported" : "Created"}</dt><dd>{date(k.origin === "imported" ? k.addedAt : k.createdAt)}</dd></div>
        <div className="wide"><dt>Fingerprint</dt><dd><code>{k.fingerprint ?? "Hidden until the key is unlocked"}</code></dd></div>
        {k.certificate && (
          <div className="wide">
            <dt>Certificate</dt>
            <dd>
              <span>{k.certificate.name || "Unnamed"}, for {list(k.certificate.users) || "nobody"}. </span>
              <span className={cx(k.certificate.expired && "warn")}>{k.certificate.expired ? `Expired on ${date(k.certificate.until)}, so it is not used.` : k.certificate.until ? `Valid until ${date(k.certificate.until)}.` : "Does not expire."}</span>
            </dd>
          </div>
        )}
        <div className="wide">
          <dt>Cord</dt>
          <dd className="cord-picker" role="radiogroup" aria-label="Cord colour">
            {CORD_NAMES.map((n, i) => (
              <button key={n} type="button" role="radio" aria-checked={i === k.cord} aria-label={n} title={n} onClick={() => void edit({ cord: i })}><Jack cord={i} state="plug" size={24} /></button>
            ))}
          </dd>
        </div>
      </dl>

      <section className="half half-public">
        <header>
          <h2>Public key</h2>
          <p>Safe to share. Give it to a server or a service to be let in.</p>
        </header>
        {pub ? (
          <>
            <Segmented label="Format" value={form} onChange={setForm} options={[{ value: "line", label: "Key only" }, { value: "block", label: "With description" }]} />
            <pre className="public-text" tabIndex={0} aria-label="Public key">{pub[form].trim()}</pre>
            <div className="row">
              <CopyButton tone="primary" copy={async () => (await attempt(ipc.call("copy_public_key", { id: k.id, form }))).ok}>Copy public key</CopyButton>
              <Button
                icon="download"
                onClick={async () => {
                  const r = await attempt(ipc.call<string | null>("export_public_key", { id: k.id }));
                  if (r.ok && r.value) toast(`Saved ${baseName(r.value)}.`);
                }}
              >
                Export .pub file
              </Button>
              {snap.canShare && (
                <Button
                  icon="share"
                  onClick={(e) => {
                    const r = e.currentTarget.getBoundingClientRect();
                    void attempt(ipc.call("share_public_key", { id: k.id, form, x: r.left + r.width / 2, y: r.bottom }));
                  }}
                >
                  Share
                </Button>
              )}
              {(k.hasPrivate || k.inAgent) && snap.hosts.length > 0 && (
                <MenuButton
                  className="btn btn-plain"
                  label="Put on a server"
                  items={() => [
                    { heading: `Put ${k.name} on` },
                    ...[...snap.hosts].sort(byUse).map((h) => ({ label: h.name, icon: "hosts" as const, run: () => set({ installing: { hostId: h.id, profileId: h.defaultProfileId, keyId: k.id } }) })),
                  ]}
                >
                  <Icon name="upload" /> Put on a server
                </MenuButton>
              )}
              {!k.hasPublic && k.hasPrivate && <Button icon="fileKey" onClick={() => void withPassphrase("public")}>Create .pub file</Button>}
            </div>
            {k.mismatched && <p className="warn">The .pub file beside this key belongs to a different key. This is the right one, read from the private key.</p>}
          </>
        ) : (
          <>
            <p className="muted">The public half is not on this computer as a file. It can be worked out from the private key.</p>
            {k.hasPrivate && <div className="row"><Button icon="fileKey" onClick={() => void withPassphrase("public")}>Create .pub file</Button></div>}
          </>
        )}
      </section>

      <section className="half half-private">
        <header>
          <h2><Icon name="lock" size={15} /> Private key</h2>
          <p>{k.hasPrivate ? "Stays in its file on this computer. Patchbay never shows it or sends it anywhere." : k.privatePath ? "The file is missing. Put it back, or choose another key for the hosts that use it." : "Not on this computer. Hosts can use it only through the SSH agent."}</p>
        </header>
        {k.hasPrivate && (
          <>
            <ul className="states">
              <li>{k.hardware ? "Held on a security key" : k.encrypted ? "Protected by a passphrase" : "No passphrase"}{k.hasSavedPassphrase && `, saved in ${VAULT}`}</li>
              <li>{k.inAgent ? "Loaded in the SSH agent" : "Not in the SSH agent"}</li>
              <li className={cx(k.tooOpen && "warn")}>{k.tooOpen ? "Other accounts on this computer can read it" : "Only you can read it"}</li>
            </ul>
            <div className="row">
              {k.tooOpen && <Button tone="primary" onClick={() => void act("fix_key_permissions", "Only you can read this key now.")}>Make it private</Button>}
              {snap.agentRunning && !k.hardware && (k.inAgent
                ? <Button icon="agent" onClick={() => void act("remove_from_agent", `${k.name} is no longer in the agent.`)}>Remove from agent</Button>
                : <Button icon="agent" onClick={() => void withPassphrase("agent")}>Add to agent</Button>)}
              {k.hasSavedPassphrase && <Button onClick={() => void act("forget_passphrase", "Forgot the saved passphrase.")}>Forget passphrase</Button>}
              <Button icon="reveal" onClick={() => void act("reveal_key")}>{REVEAL}</Button>
            </div>
          </>
        )}
      </section>

      <section className="half">
        <header className="half-row"><h2>Used by</h2>{used.length > 0 && !old && <Button small tone="ghost" onClick={() => set({ replacing: k.id })}>Replace this key&hellip;</Button>}</header>
        {used.length ? (
          <ul className="used">
            {used.map(({ host, profiles }) => (
              <li key={host.id}>
                <button type="button" onClick={() => set({ sheet: { host, profileId: profiles[0].id } })}>
                  <Jack cord={k.cord} size={16} /> {host.name}
                  {host.profiles.length > 1 && <small>{list(profiles.map((p) => p.name))}</small>}
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">No host yet. On the Overview, drag this key to a host to use it there.</p>
        )}
      </section>

      {used.length > 0 ? (
        <p className="muted">To take this key out of Patchbay, first choose another key for {list(used.map((u) => u.host.name))}.</p>
      ) : (
      <Button
        tone="ghost"
        className="remove"
        onClick={() =>
          ask({
            title: `Remove ${k.name} from Patchbay?`,
            body: <><p>It disappears from these lists. <strong>The key files stay where they are</strong>, so ssh and other apps keep working.</p><p>You can bring it back from Settings.</p></>,
            action: "Remove from Patchbay",
            run: async () => {
              if (await act("remove_key", `Removed ${k.name}. Its files were not touched.`)) set({ selectedKey: null });
            },
          })
        }
      >
        Remove from Patchbay
      </Button>
      )}
      {unlock && <Unlock k={k} what={unlock} onClose={() => setUnlock(null)} />}
    </article>
  );
}

function Unlock({ k, what, onClose }: { k: Key; what: "agent" | "public"; onClose: () => void }) {
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    try {
      await ipc.call(what === "agent" ? "add_to_agent" : "create_public_file", { id: k.id, passphrase: value });
      await refresh();
      toast(what === "agent" ? `${k.name} is loaded in the SSH agent.` : "Created the .pub file.");
      onClose();
    } catch (e) {
      setError(asError(e).message);
      setValue("");
    }
    setBusy(false);
  };
  return (
    <Dialog title={`Unlock ${k.name}`} onClose={onClose} busy={busy} footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!value} onClick={go}>Unlock</Button></>}>
      <form onSubmit={(e) => { e.preventDefault(); if (value) void go(); }}>
        <Field label="Passphrase" error={error}>{(id, d) => <SecretInput id={id} describedBy={d} value={value} onChange={setValue} autoFocus />}</Field>
      </form>
    </Dialog>
  );
}

const KINDS = [
  { value: "ed25519", label: "Ed25519", bits: 0, note: "Short, fast and accepted almost everywhere. The right choice unless a server says otherwise." },
  { value: "rsa", label: "RSA", bits: 4096, note: "For older servers that do not accept Ed25519. Takes a few seconds to make." },
  { value: "ecdsa", label: "ECDSA", bits: 256, note: "For systems that ask for a NIST curve." },
] as const;

function Generate() {
  const snap = useStore((s) => s.snap)!;
  const [kind, setKind] = useState<(typeof KINDS)[number]["value"]>("ed25519");
  const [bits, setBits] = useState(4096);
  const [name, setName] = useState("");
  const [file, setFile] = useState<string | null>(null);
  const [description, setDescription] = useState("");
  const [comment, setComment] = useState(`${snap.localUser}@${snap.computerName}`);
  const [pass, setPass] = useState("");
  const [repeat, setRepeat] = useState("");
  const [save, setSave] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const close = () => set({ keyDialog: null });
  const k = KINDS.find((x) => x.value === kind)!;
  const fileName = file ?? (name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "") || `id_${kind}`);
  const mismatch = repeat !== "" && pass !== repeat;

  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      const id = await ipc.call<string>("generate_key", { fileName, kind, bits, comment, passphrase: pass || null, savePassphrase: save, name: name.trim() || fileName, description });
      await refresh();
      set({ keyDialog: null, selectedKey: id, view: "keys" });
      toast(`Made ${name.trim() || fileName}. Put it on a server to use it.`);
    } catch (e) {
      const { message, hint } = asError(e);
      setError([message, hint].filter(Boolean).join(" "));
      setBusy(false);
    }
  };

  return (
    <Dialog
      title="Generate a key"
      onClose={close}
      busy={busy}
      footer={<><Button onClick={close} disabled={busy}>Cancel</Button><Button tone="primary" busy={busy} disabled={pass !== repeat} onClick={go}>{busy ? "Generating" : "Generate key"}</Button></>}
    >
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (pass === repeat) void go(); }}>
        <Field label="Name" wide>{(id) => <input id={id} className="input" autoFocus value={name} maxLength={80} placeholder="Lab H100" onChange={(e) => setName(e.target.value)} />}</Field>
        <Field label="Description" wide>{(id) => <input id={id} className="input" value={description} maxLength={300} placeholder="What this key opens" onChange={(e) => setDescription(e.target.value)} />}</Field>
        <Field label="Type" hint={k.note} wide>
          {() => (
            <div className="row">
              <Segmented label="Key type" value={kind} options={KINDS.map(({ value, label }) => ({ value, label }))} onChange={(v) => { setKind(v); setBits(KINDS.find((x) => x.value === v)!.bits); }} />
              {kind !== "ed25519" && (
                <select className="input short" aria-label="Key size" value={bits} onChange={(e) => setBits(Number(e.target.value))}>
                  {(kind === "rsa" ? [3072, 4096] : [256, 384, 521]).map((b) => <option key={b} value={b}>{b} bits</option>)}
                </select>
              )}
            </div>
          )}
        </Field>
        <Field label="File name" hint={`Saved in ${tidy(snap.sshDir)}, with ${fileName}.pub beside it.`} error={error} wide>
          {(id, d) => <input id={id} aria-describedby={d} className="input mono" value={fileName} spellCheck={false} onChange={(e) => setFile(e.target.value)} />}
        </Field>
        <Field label="Passphrase" hint="Optional, but it protects the key if someone copies the file.">{(id, d) => <SecretInput id={id} describedBy={d} value={pass} onChange={setPass} />}</Field>
        <Field label="Repeat passphrase" error={mismatch ? "The two passphrases differ." : null}>{(id, d) => <SecretInput id={id} describedBy={d} value={repeat} onChange={setRepeat} />}</Field>
        {pass && <div className="field-wide"><Check checked={save} onChange={setSave}>Save the passphrase in {VAULT}</Check></div>}
        <Field label="Comment" hint="Public. Shown at the end of the public key." wide>{(id, d) => <input id={id} aria-describedby={d} className="input" value={comment} maxLength={200} onChange={(e) => setComment(e.target.value)} />}</Field>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

function Import({ c, onClose }: { c: ImportCandidate; onClose: () => void }) {
  const base = c.fileName.replace(/\.(pub|pem|key|ppk)$/, "");
  const [name, setName] = useState(base);
  const [description, setDescription] = useState("");
  const [place, setPlace] = useState<"copy" | "keep">(c.inSshDir ? "keep" : "copy");
  const [file, setFile] = useState(base.replace(/[^\w.@-]+/g, "_"));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    try {
      const id = await ipc.call<string>("import_key", { token: c.token, copyAs: place === "copy" ? file : null, name, description });
      await refresh();
      set({ selectedKey: id, view: "keys" });
      toast(`Imported ${name}.`);
      onClose();
    } catch (e) {
      const { message, hint } = asError(e);
      setError([message, hint].filter(Boolean).join(" "));
      setBusy(false);
    }
  };
  return (
    <Dialog title={c.isPrivate ? "Import a private key" : "Import a public key"} onClose={onClose} busy={busy} footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!name.trim()} onClick={go}>Import key</Button></>}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); void go(); }}>
        <dl className="facts field-wide">
          <div className="wide"><dt>File</dt><dd><code>{tidy(c.folder + (c.folder.includes("\\") ? "\\" : "/"))}{c.fileName}</code></dd></div>
          <div><dt>Type</dt><dd>{keyType(c)}{c.encrypted && ", with a passphrase"}</dd></div>
          {c.fingerprint && <div className="wide"><dt>Fingerprint</dt><dd><code>{c.fingerprint}</code></dd></div>}
        </dl>
        <Field label="Name" wide>{(id) => <input id={id} className="input" autoFocus value={name} maxLength={80} onChange={(e) => setName(e.target.value)} />}</Field>
        <Field label="Description" wide>{(id) => <input id={id} className="input" value={description} maxLength={300} placeholder="What this key opens" onChange={(e) => setDescription(e.target.value)} />}</Field>
        {!c.inSshDir && (
          <Field label="Where to keep it" hint={place === "copy" ? "The original file stays where it is." : "If you move or delete the file, hosts that use it stop working."} wide>
            {() => <Segmented label="Where to keep it" value={place} onChange={setPlace} options={[{ value: "copy", label: "Copy to .ssh" }, { value: "keep", label: "Use it where it is" }]} />}
          </Field>
        )}
        {place === "copy" && <Field label="File name" error={error} wide>{(id, d) => <input id={id} aria-describedby={d} className="input mono" value={file} spellCheck={false} onChange={(e) => setFile(e.target.value)} />}</Field>}
        {place === "keep" && error && <p className="bad field-wide" role="alert">{error}</p>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

export const restoreKey = async (id: string) => {
  if ((await attempt(ipc.call("restore_key", { id }))).ok) await refresh();
};
