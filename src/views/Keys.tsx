import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { Cursor } from "../components/Cursor";
import { ask } from "../components/Overlays";
import { Acts, Address, Editable, Fact, Facts, Page } from "../components/Page";
import { plugMenu } from "../components/hostMenu";
import { Button, Check, CopyButton, Dialog, Field, MenuButton, SecretInput, Segmented, cx } from "../components/ui";
import { seenOn } from "../lib/access";
import { CORD_NAMES } from "../lib/cords";
import { date, list } from "../lib/format";
import { address, byUse, hostsUsing, speaksSsh } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { advice } from "../lib/keyAdvice";
import { REVEAL, VAULT, baseName } from "../lib/platform";
import { attempt, choose, get, go, refresh, set, tidy, toast, useStore } from "../lib/store";
import type { ImportCandidate, Key } from "../lib/types";

export const keyType = (k: { algorithm: string | null; bits: number | null }) =>
  k.algorithm ? (k.algorithm === "Ed25519" || !k.bits ? k.algorithm : `${k.algorithm} ${k.bits}`) : "Unknown type";

/** Starts an import, whether the file was chosen or dropped on the window. */
export function offerImport(c: ImportCandidate) {
  const known = get().snap?.keys.find((k) => k.id === c.alreadyKnown && !k.hidden);
  go("keys");
  set({ importing: known ? null : c });
  if (!known) return;
  choose("keys", known.id);
  toast(`That key is already here as ${known.name}.`);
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
  const picked = useStore((s) => s.chosen.keys);
  const dialog = useStore((s) => s.keyDialog);
  const candidate = useStore((s) => s.importing);
  const [text, setText] = useState("");
  const [renaming, setRenaming] = useState<string | null>(null);
  const all = snap.keys.filter((k) => !k.hidden).sort((a, b) => hostsUsing(b.id, snap.hosts).length - hostsUsing(a.id, snap.hosts).length || a.name.localeCompare(b.name));
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const keys = all.filter((k) => words.every((w) => [k.name, k.description, k.fileName, keyType(k)].join("\n").toLowerCase().includes(w)));
  const current = keys.find((k) => k.id === picked) ?? keys[0];

  const pick = async () => {
    const r = await attempt(ipc.call<ImportCandidate | null>("pick_import"));
    if (r.ok && r.value) offerImport(r.value);
  };

  return (
    <>
      <Page
        label="Keys"
        groups={[{
          id: "keys",
          names: keys.map((k) => {
            const used = hostsUsing(k.id, snap.hosts).map((x) => x.host.name);
            const bad = problems(k)[0];
            const opens = used.length ? list(used) : "Not used yet";
            return {
              id: k.id, name: k.name, cord: k.cord, state: used.length ? "live" : "idle", says: used.length ? `opens ${opens}` : opens,
              note: <span title={opens}>{opens}</span>, more: bad ? <span className="bad">{bad}</span> : keyType(k),
            };
          }),
        }]}
        rows={all.length}
        every={all.map((x) => x.name)}
        picked={picked === current?.id}
        chosen={current?.id}
        onChoose={(id) => choose("keys", id)}
        onOpen={setRenaming}
        renaming={renaming ? { id: renaming, label: "Key name", done: (name) => {
          const k = all.find((x) => x.id === renaming);
          setRenaming(null);
          if (k && name) void edit(k, { name });
        } } : null}
        find={all.length ? { value: text, set: setText, placeholder: "Type to find a key" } : undefined}
        panel={current && <Detail key={current.id} k={current} onRename={() => setRenaming(current.id)} />}
        empty={
          !all.length ? (
            <div className="nothing">
              <h1>No keys yet</h1>
              <p>There are none in {tidy(snap.sshDir)}. Generate one, or import a key file from somewhere else on this computer.</p>
              <div className="row">
                <Button tone="primary" onClick={() => set({ keyDialog: "generate" })}>Generate a key</Button>
                <Button onClick={pick}>Import a key</Button>
              </div>
            </div>
          ) : !keys.length ? (
            <div className="nothing"><h1>No key matches</h1><div className="row"><Button onClick={() => setText("")}>Clear search</Button></div></div>
          ) : undefined
        }
        foot={
          <>
            <button type="button" onClick={() => void pick()}>Import a key</button>
            <button type="button" className="strong" onClick={() => set({ keyDialog: "generate" })}>Generate a key</button>
          </>
        }
      />
      {dialog === "generate" && <Generate />}
      {candidate && <Import c={candidate} onClose={() => set({ importing: null })} />}
    </>
  );
}

async function edit(k: Key, change: Partial<{ name: string; description: string; cord: number }>) {
  if ((await attempt(ipc.call("edit_key", { id: k.id, name: k.name, description: k.description, cord: k.cord, ...change }))).ok) await refresh();
}

function Detail({ k, onRename }: { k: Key; onRename: () => void }) {
  const snap = useStore((s) => s.snap)!;
  const [pub, setPub] = useState<{ line: string; block: string } | null>(null);
  const [form, setForm] = useState<"line" | "block">("line");
  const [unlock, setUnlock] = useState<"agent" | "public" | null>(null);
  const used = hostsUsing(k.id, snap.hosts);
  const also = k.fingerprint ? seenOn(k.fingerprint, snap.hosts, snap.access).filter((h) => !used.some((u) => u.host.id === h.id)) : [];
  const old = advice(k);

  useEffect(() => {
    let on = true;
    ipc.call<{ line: string; block: string }>("public_key", { id: k.id }).then((p) => on && setPub(p), () => on && setPub(null));
    return () => void (on = false);
  }, [k]);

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
  const remove = () =>
    ask({
      title: `Remove ${k.name} from Patchbay?`,
      body: <><p>It disappears from these lists. <strong>The key files stay where they are</strong>, so ssh and other apps keep working.</p><p>You can bring it back from Settings.</p></>,
      action: "Remove from Patchbay",
      run: async () => {
        if (await act("remove_key", `Removed ${k.name}. Its files were not touched.`)) set((s) => ({ chosen: { ...s.chosen, keys: undefined } }));
      },
    });

  return (
    <>
      <Acts>
        {pub && <CopyButton tone="primary" icon={null} copy={async () => (await attempt(ipc.call("copy_public_key", { id: k.id, form }))).ok}>Copy public key</CopyButton>}
        {(k.hasPrivate || k.inAgent) && snap.hosts.some(speaksSsh) && (
          <MenuButton
            className="btn btn-plain"
            label="Put on a server"
            items={() => [
              { heading: `Put ${k.name} on` },
              ...snap.hosts.filter(speaksSsh).sort(byUse).map((h) => ({ label: h.name, icon: "hosts" as const, run: () => set({ installing: { hostId: h.id, profileId: h.defaultProfileId, keyId: k.id } }) })),
            ]}
          >
            Put on a server
          </MenuButton>
        )}
        <MenuButton
          className="btn btn-plain"
          label={`More for ${k.name}`}
          right
          items={() => [
            { label: "Rename", icon: "edit", run: onRename },
            { label: "Replace this key\u2026", icon: "reload", disabled: !used.length, run: () => set({ replacing: k.id }) },
            "line",
            { label: "Remove from Patchbay\u2026", icon: "close", note: used.length ? "In use" : undefined, disabled: used.length > 0, run: remove },
          ]}
        >
          More
        </MenuButton>
      </Acts>

      {k.tooOpen && (
        <div className="failure" role="status">
          <h3>Other accounts on this computer can read it</h3>
          <p>ssh refuses keys like this one.</p>
          <div className="row"><Button small tone="primary" onClick={() => void act("fix_key_permissions", "Only you can read this key now.")}>Make it private</Button></div>
        </div>
      )}
      {old && (
        <div className="failure">
          <h3 className={cx(!old.weak && "plain-head")}>{old.long}</h3>
          {used.length > 0 && <p><button type="button" className="link" onClick={() => set({ replacing: k.id })}>Replace it</button></p>}
        </div>
      )}

      <Facts>
        <Fact name="About"><Editable label="Description" placeholder="Add a description" value={k.description} max={300} onSave={(description) => void edit(k, { description })} /></Fact>
        <Fact name="Type">{keyType(k)}</Fact>
        <Fact name="File"><code>{tidy(k.privatePath ?? k.publicPath)}</code></Fact>
        <Fact name="Fingerprint"><code>{k.fingerprint ?? "Hidden until the key is unlocked"}</code></Fact>
        <Fact name={k.origin === "imported" ? "Imported" : "Created"}>{date(k.origin === "imported" ? k.addedAt : k.createdAt)}</Fact>
        {also.length > 0 && <Fact name="Also on"><span>{list(also.map((h) => h.name))}</span><small>Found there, though no host here uses it for that.</small></Fact>}
        {k.certificate && (
          <Fact name="Certificate">
            {k.certificate.name || "Unnamed"}, for {list(k.certificate.users) || "nobody"}.{" "}
            <span className={cx(k.certificate.expired && "bad")}>{k.certificate.expired ? `Expired on ${date(k.certificate.until)}, so it is not used.` : k.certificate.until ? `Valid until ${date(k.certificate.until)}.` : "Does not expire."}</span>
          </Fact>
        )}
        <Fact name="Colour">
          <div className="colours" role="radiogroup" aria-label="Colour">
            {CORD_NAMES.map((n, i) => (
              <button key={n} type="button" role="radio" aria-checked={i === k.cord} aria-label={n} title={n} onClick={() => void edit(k, { cord: i })}><Cursor cord={i} state="live" /></button>
            ))}
          </div>
        </Fact>
      </Facts>

      <section>
        <h2>Opens</h2>
        <ul className="opens">
          {used.map(({ host, profiles }) => (
            <li key={host.id}>
              <button type="button" onClick={() => choose("hosts", host.id)}>
                <strong>{host.name}<Cursor cord={k.cord} /></strong>
                {profiles.map((p) => <small key={p.id}><Address>{address(p)}</Address>{host.profiles.length > 1 && ` as ${p.name}`}</small>)}
              </button>
            </li>
          ))}
        </ul>
        {!used.length && <p className="muted">No host yet.</p>}
        {snap.hosts.some(speaksSsh) && <div className="row"><MenuButton className="link" label={`Use ${k.name} for a host`} items={() => plugMenu(k)}>Use it for a host</MenuButton></div>}
      </section>

      <section className="half">
        <header>
          <h2>Public key</h2>
          <p>Safe to share. Give it to a server or a service to be let in.</p>
        </header>
        {pub ? (
          <>
            <Segmented label="Format" value={form} onChange={setForm} options={[{ value: "line", label: "Key only" }, { value: "block", label: "With description" }]} />
            <pre className="public-text" tabIndex={0} aria-label="Public key">{pub[form].trim()}</pre>
            <div className="row">
              <Button
                small
                onClick={async () => {
                  const r = await attempt(ipc.call<string | null>("export_public_key", { id: k.id }));
                  if (r.ok && r.value) toast(`Saved ${baseName(r.value)}.`);
                }}
              >
                Export .pub file
              </Button>
              {snap.canShare && (
                <Button
                  small
                  onClick={(e) => {
                    const r = e.currentTarget.getBoundingClientRect();
                    void attempt(ipc.call("share_public_key", { id: k.id, form, x: r.left + r.width / 2, y: r.bottom }));
                  }}
                >
                  Share
                </Button>
              )}
              {!k.hasPublic && k.hasPrivate && <Button small onClick={() => void withPassphrase("public")}>Create .pub file</Button>}
            </div>
            {k.mismatched && <p className="bad">The .pub file beside this key belongs to a different key. This is the right one, read from the private key.</p>}
          </>
        ) : (
          <>
            <p className="muted">The public half is not on this computer as a file. It can be worked out from the private key.</p>
            {k.hasPrivate && <div className="row"><Button small onClick={() => void withPassphrase("public")}>Create .pub file</Button></div>}
          </>
        )}
      </section>

      <section className="half">
        <header>
          <h2><Icon name="lock" size={14} /> Private key</h2>
          <p>{k.hasPrivate ? "Stays in its file on this computer. Patchbay never shows it or sends it anywhere." : k.privatePath ? "The file is missing. Put it back, or choose another key for the hosts that use it." : "Not on this computer. Hosts can use it only through the SSH agent."}</p>
        </header>
        {k.hasPrivate && (
          <>
            <ul className="states">
              <li>{k.hardware ? "Held on a security key" : k.encrypted ? "Protected by a passphrase" : "No passphrase"}{k.hasSavedPassphrase && `, saved in ${VAULT}`}</li>
              <li>{k.inAgent ? "Loaded in the SSH agent" : "Not in the SSH agent"}</li>
              {!k.tooOpen && <li>Only you can read it</li>}
            </ul>
            <div className="row">
              {snap.agentRunning && !k.hardware && (k.inAgent
                ? <Button small onClick={() => void act("remove_from_agent", `${k.name} is no longer in the agent.`)}>Remove from agent</Button>
                : <Button small onClick={() => void withPassphrase("agent")}>Add to agent</Button>)}
              {k.hasSavedPassphrase && <Button small onClick={() => void act("forget_passphrase", "Forgot the saved passphrase.")}>Forget passphrase</Button>}
              <Button small onClick={() => void act("reveal_key")}>{REVEAL}</Button>
            </div>
          </>
        )}
      </section>
      {unlock && <Unlock k={k} what={unlock} onClose={() => setUnlock(null)} />}
    </>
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
      set({ keyDialog: null });
      choose("keys", id);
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
      choose("keys", id);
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
          <div><dt>File</dt><dd><code>{tidy(c.folder + (c.folder.includes("\\") ? "\\" : "/"))}{c.fileName}</code></dd></div>
          <div><dt>Type</dt><dd>{keyType(c)}{c.encrypted && ", with a passphrase"}</dd></div>
          {c.fingerprint && <div><dt>Fingerprint</dt><dd><code>{c.fingerprint}</code></dd></div>}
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
