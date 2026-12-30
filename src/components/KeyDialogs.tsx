// Putting a key on servers. Only the public half ever goes there.

import { useState } from "react";
import { byUse, hostsUsing } from "../lib/hosts";
import { type Task, set, toast, useStore } from "../lib/store";
import { forget, start, stop } from "../lib/tasks";
import type { Host, Key } from "../lib/types";
import { PromptCard, stageSays } from "./Connecting";
import { Icon } from "./Icon";
import { Cursor } from "./Cursor";
import { Button, Check, Dialog, Field, cx } from "./ui";

const keyOf = (hostId: string, profileId: string) => `key:${hostId}:${profileId}`;
const usable = (k: Key) => !k.hidden && (k.hasPrivate || k.inAgent);

export function KeyDialogs() {
  const installing = useStore((s) => s.installing);
  const replacing = useStore((s) => s.replacing);
  return (
    <>
      {installing && <Install key={installing.hostId + installing.keyId} {...installing} />}
      {replacing && <Replace key={replacing} id={replacing} />}
    </>
  );
}

function Progress({ t }: { t: Task }) {
  const keys = useStore((s) => s.snap!.keys);
  if (t.prompts[0]) return <PromptCard key={t.prompts[0].id} id={t.prompts[0].id} q={t.prompts[0].question} keys={keys} />;
  return <p className="installing" role="status"><span className="spinner" aria-hidden /> {t.stage?.stage === "openingShell" ? "Adding the key and trying it" : stageSays(t.stage?.stage ?? "resolving", false)}</p>;
}

function Install({ hostId, profileId, keyId: given }: { hostId: string; profileId: string; keyId: string }) {
  const snap = useStore((s) => s.snap)!;
  const used = snap.hosts.find((h) => h.id === hostId)?.profiles.find((p) => p.id === profileId);
  const choices = snap.keys.filter((k) => usable(k) && !(used?.auth === "key" && used.keyId === k.id));
  const [keyId, setKeyId] = useState(given || choices[0]?.id || "");
  const name = keyOf(hostId, profileId);
  const [begun, setBegun] = useState(false);
  const t = useStore((s) => (begun ? s.tasks[name] : undefined));
  const host = snap.hosts.find((h) => h.id === hostId);
  const key = snap.keys.find((k) => k.id === keyId);
  const profile = host?.profiles.find((p) => p.id === profileId);
  if (!host || !key || !profile) return null;
  const busy = t && t.state !== "ended";
  const close = () => {
    forget(name);
    set({ installing: null });
  };
  const go = async () => {
    setBegun(true);
    const end = await start({ key: name, hostId, profileId, purpose: { kind: "install", keyId } });
    if (!end.installed) return;
    toast(end.installed.added ? `${key.name} is on ${host.name}, and is now used for it.` : `${key.name} was already on ${host.name}. It is now used for it.`);
    close();
  };
  const with_ = profile.auth === "key" ? (snap.keys.find((k) => k.id === profile.keyId)?.name ?? "its key") : profile.auth === "agent" ? "the SSH agent" : "its password";
  return (
    <Dialog
      title={given ? `Put ${key.name} on ${host.name}` : `Put a key on ${host.name}`}
      onClose={close}
      footer={busy ? <Button onClick={() => stop(name)}>Stop</Button> : <><Button onClick={close}>Cancel</Button><Button tone="primary" onClick={() => void go()}>{t ? "Try again" : "Put it there"}</Button></>}
    >
      {busy ? (
        <Progress t={t} />
      ) : (
        <div className="prose">
          {t?.error && t.error.code !== "cancelled" && <div className="failure" role="alert"><h3>{t.error.message}</h3>{t.error.hint && <p>{t.error.hint}</p>}</div>}
          {!given && (
            <Field label="Key">
              {(i) => (
                <div className="with-cursor">
                  <Cursor cord={key.cord} state="live" />
                  <select id={i} className="input" value={keyId} onChange={(e) => setKeyId(e.target.value)}>{choices.map((k) => <option key={k.id} value={k.id}>{k.name}</option>)}</select>
                </div>
              )}
            </Field>
          )}
          <p>Patchbay signs in with {with_}, adds the public key to <code>~/.ssh/authorized_keys</code>, and checks that it opens the door. Only then does {host.name} start using it.</p>
          <p>The private key stays on this computer.</p>
        </div>
      )}
    </Dialog>
  );
}

function Replace({ id }: { id: string }) {
  const snap = useStore((s) => s.snap)!;
  const tasks = useStore((s) => s.tasks);
  const old = snap.keys.find((k) => k.id === id);
  const others = snap.keys.filter((k) => usable(k) && k.id !== id);
  // The list is fixed at the start, because each host leaves it once it has the new key.
  const [rows] = useState(() => hostsUsing(id, snap.hosts).sort((a, b) => byUse(a.host, b.host)).flatMap(({ host, profiles }) => profiles.map((p) => ({ host, p, name: keyOf(host.id, p.id) }))));
  const [next, setNext] = useState(others.filter((k) => k.algorithm === "Ed25519").sort((a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0))[0]?.id ?? "");
  const [on, setOn] = useState(new Set(rows.map((r) => r.name)));
  const [remove, setRemove] = useState(true);
  const [running, setRunning] = useState(false);
  const [done, setDone] = useState<Set<string>>(new Set());
  const left = rows.filter((r) => on.has(r.name) && !done.has(r.name));
  const key = others.find((k) => k.id === next);
  if (!old) return null;
  const close = () => {
    rows.forEach((r) => forget(r.name));
    set({ replacing: null });
  };
  const go = async () => {
    setRunning(true);
    for (const r of left) {
      const t = await start({ key: r.name, hostId: r.host.id, profileId: r.p.id, purpose: { kind: "install", keyId: next, ...(remove && { replaces: id }) } });
      if (t.installed) setDone((d) => new Set(d).add(r.name));
      if (t.byUser || t.error?.code === "cancelled") break;
    }
    setRunning(false);
  };
  const busyTask = running ? rows.map((r) => tasks[r.name]).find((t) => t && t.state !== "ended") : undefined;
  const note = (r: { name: string; host: Host }) => {
    const t = tasks[r.name];
    if (done.has(r.name)) return remove && t?.installed?.removed ? "Replaced" : "Uses the new key";
    if (!t) return "";
    if (t.state !== "ended") return "Working";
    return t.byUser ? "Stopped" : (t.error?.message ?? "");
  };
  return (
    <Dialog
      title={`Replace ${old.name}`}
      onClose={close}
      busy={running}
      footer={
        running ? <Button onClick={() => rows.forEach((r) => tasks[r.name]?.state !== "ended" && stop(r.name))}>Stop</Button> : !left.length && done.size ? <Button tone="primary" onClick={close}>Done</Button> : (
          <><Button onClick={close}>Close</Button><Button tone="primary" disabled={!key || !left.length} onClick={() => void go()}>{done.size ? "Try the rest" : "Replace"}</Button></>
        )
      }
    >
      <div className="form">
        {others.length ? (
          <Field label="New key" wide>
            {(i) => (
              <div className="with-cursor">
                <Cursor cord={key?.cord} state={key ? "live" : "idle"} />
                <select id={i} className="input" value={next} disabled={running || done.size > 0} onChange={(e) => setNext(e.target.value)}>
                  {!key && <option value="">Choose a key</option>}
                  {others.map((k) => <option key={k.id} value={k.id}>{k.name}</option>)}
                </select>
              </div>
            )}
          </Field>
        ) : (
          <div className="prose field-wide"><p>There is no other key to use yet. Generate one first, then come back.</p><div className="row"><Button icon="key" onClick={() => set({ replacing: null, view: "keys", keyDialog: "generate" })}>Generate a key</Button></div></div>
        )}
        {rows.length ? (
          <ul className="replace field-wide">
            {rows.map((r) => (
              <li key={r.name}>
                <Check checked={on.has(r.name)} disabled={running || done.has(r.name)} onChange={(v) => setOn((s) => { const n = new Set(s); if (v) n.add(r.name); else n.delete(r.name); return n; })}>
                  {r.host.name}<Cursor cord={done.has(r.name) ? key?.cord : old.cord} state={done.has(r.name) ? "live" : tasks[r.name]?.error && !tasks[r.name].byUser ? "failed" : tasks[r.name] && tasks[r.name].state !== "ended" ? "busy" : "idle"} />{r.host.profiles.length > 1 && <small> {r.p.name}</small>}
                </Check>
                <small className={cx(!!tasks[r.name]?.error && !tasks[r.name].byUser && "bad")}>{note(r)}</small>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted field-wide">No host uses this key.</p>
        )}
        {busyTask?.prompts.length ? <div className="field-wide"><Progress t={busyTask} /></div> : null}
        <div className="field-wide checks">
          <Check checked={remove} disabled={running} onChange={setRemove}>Take the old key off each server once the new one works</Check>
          <p className="field-note"><Icon name="lock" size={12} /> The old key&rsquo;s files stay on this computer. Patchbay never deletes them.</p>
        </div>
      </div>
    </Dialog>
  );
}
