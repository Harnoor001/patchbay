import { useCallback, useEffect, useState } from "react";
import { ask } from "../components/Overlays";
import { Button, Dialog, Field, IconButton } from "../components/ui";
import { asError, ipc } from "../lib/ipc";
import { attempt } from "../lib/store";

interface Authority {
  patterns: string;
  fingerprint: string;
  comment: string;
  /** In the user's own known_hosts, so it can be taken out. */
  own: boolean;
}

/** Keys that may vouch for servers, so that each new one does not have to be checked by hand. */
export function Authorities() {
  const [all, setAll] = useState<Authority[]>([]);
  const [adding, setAdding] = useState(false);
  const load = useCallback(() => void ipc.call<Authority[]>("authorities").then(setAll, () => {}), []);
  useEffect(load, [load]);
  const remove = (a: Authority) =>
    ask({
      title: `Stop trusting ${a.comment || "this authority"}?`,
      body: <p>Servers at {a.patterns.replaceAll(",", ", ")} are then checked one by one again.</p>,
      action: "Stop trusting it",
      run: async () => {
        await attempt(ipc.call("remove_authority", { patterns: a.patterns, fingerprint: a.fingerprint }));
        load();
      },
    });
  return (
    <section>
      <h2>Certificate authorities</h2>
      <p className="muted">Companies and universities often sign their servers&rsquo; keys. Trust the signing key once, and you are not asked about each server. Kept in ~/.ssh/known_hosts, so ssh trusts it too.</p>
      {all.length > 0 && (
        <ul className="pick-list">
          {all.map((a) => (
            <li key={a.patterns + a.fingerprint} className="pick-row">
              <span className="grow"><strong>{a.comment || a.patterns}</strong><small>{a.comment && `${a.patterns.replaceAll(",", ", ")}, `}<code>{a.fingerprint}</code></small></span>
              {a.own && <IconButton icon="close" size={14} label={`Stop trusting ${a.comment || a.patterns}`} onClick={() => remove(a)} />}
            </li>
          ))}
        </ul>
      )}
      <div className="row"><Button icon="plus" onClick={() => setAdding(true)}>Trust an authority</Button></div>
      {adding && <Add onClose={() => setAdding(false)} onDone={load} />}
    </section>
  );
}

function Add({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [patterns, setPatterns] = useState("");
  const [key, setKey] = useState("");
  const [error, setError] = useState<string | null>(null);
  const ready = !!patterns.trim() && !!key.trim();
  const go = async () => {
    try {
      await ipc.call("add_authority", { patterns, key });
      onDone();
      onClose();
    } catch (e) {
      setError(asError(e).message);
    }
  };
  return (
    <Dialog title="Trust an authority" onClose={onClose} footer={<><Button onClick={onClose}>Cancel</Button><Button tone="primary" disabled={!ready} onClick={go}>Trust it</Button></>}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (ready) void go(); }}>
        <p className="field-wide muted">Whoever holds this key can vouch for any server you name here. Get it from the people who run them, in a way you trust.</p>
        <Field label="Servers" hint="Names or patterns, separated by commas" wide>{(id, d) => <input id={id} aria-describedby={d} className="input mono" value={patterns} placeholder="*.example.com" autoFocus spellCheck={false} autoCapitalize="off" autoCorrect="off" onChange={(e) => { setPatterns(e.target.value); setError(null); }} />}</Field>
        <Field label="Public key of the authority" error={error} wide>{(id, d) => <textarea id={id} aria-describedby={d} className="input mono" rows={3} value={key} placeholder="ssh-ed25519 AAAA…" spellCheck={false} onChange={(e) => { setKey(e.target.value); setError(null); }} />}</Field>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}
