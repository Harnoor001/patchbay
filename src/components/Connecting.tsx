import { type KeyboardEvent, type ReactNode, useState } from "react";
import type { Answer, Key, Question, SessionEvent, Stage } from "../lib/types";
import { ipc } from "../lib/ipc";
import { VAULT } from "../lib/platform";
import { attempt } from "../lib/store";
import { Icon } from "./Icon";
import { Jack, cordColor } from "./Jack";
import { Button, Check, Field, SecretInput } from "./ui";

export const STAGES: Record<Stage, string> = {
  resolving: "Finding the address",
  connecting: "Connecting",
  verifying: "Checking the server\u2019s identity",
  authenticating: "Signing in",
  openingShell: "Opening the shell",
};

type StageEvent = Extract<SessionEvent, { type: "stage" }>;

/** The route being plugged in: this computer, each jump host, then the target. */
export function Route({ stage, names, cord, state }: { stage: Omit<StageEvent, "type"> | null; names: string[]; cord?: number | null; state: "busy" | "done" | "failed" }) {
  const at = state === "done" ? names.length : (stage?.hop ?? 1) - 1;
  return (
    <ol className="route" style={{ color: cordColor(cord) }}>
      <li className="done"><Jack size={36} cord={cord} state="plug" /><span>This computer</span></li>
      {names.map((n, i) => {
        const s = i < at ? "done" : i > at ? "wait" : state;
        return (
          <li key={i} className={s}>
            <i className="route-cord" />
            <Jack size={36} cord={cord} state={s === "done" ? "live" : s === "busy" ? "busy" : s === "failed" ? "failed" : "idle"} />
            <span>{n}</span>
          </li>
        );
      })}
    </ol>
  );
}

export function PromptCard({ id, q, keys }: { id: string; q: Question; keys?: Key[] }) {
  const [sent, setSent] = useState(false);
  const answer = (a: Answer) => {
    setSent(true);
    void attempt(ipc.call("answer_prompt", { id, answer: a }));
  };
  const props = { answer, sent };
  if (q.kind === "hostKey") return q.status === "changed" ? <ChangedKey q={q} {...props} /> : <NewServer q={q} {...props} />;
  return <Secrets q={q} keys={keys} {...props} />;
}

type HostKeyQuestion = Extract<Question, { kind: "hostKey" }>;
interface CardProps {
  answer: (a: Answer) => void;
  sent: boolean;
}

const keyKind = (a: string) => ({ "ssh-ed25519": "Ed25519", "ssh-rsa": "RSA" })[a] ?? (a.startsWith("ecdsa") ? "ECDSA" : a);
const place = (q: HostKeyQuestion) => (q.port === 22 ? q.host : `${q.host}, port ${q.port}`);

function NewServer({ q, answer, sent }: { q: HostKeyQuestion } & CardProps) {
  return (
    <div className="prompt" role="group" aria-label="Server identity">
      <h3>{q.status === "otherTypes" ? "This server has a new kind of key" : "First time connecting to this server"}</h3>
      <p>
        {q.status === "otherTypes"
          ? `You already trust ${place(q)}, but with a different type of key. That can happen after an update. If you did not expect it, check with whoever runs the server.`
          : `Patchbay has not seen ${place(q)} before. To be sure it is the right machine, compare this fingerprint with one from whoever runs it.`}
      </p>
      <dl className="prints"><div><dt>{keyKind(q.algorithm)}</dt><dd><code>{q.fingerprint}</code></dd></div></dl>
      <div className="row">
        <Button tone="primary" autoFocus disabled={sent} onClick={() => answer({ kind: "trust" })}>Trust and connect</Button>
        <Button disabled={sent} onClick={() => answer({ kind: "trustOnce" })}>Just this once</Button>
        <Button tone="ghost" disabled={sent} onClick={() => answer({ kind: "cancel" })}>Cancel</Button>
      </div>
    </div>
  );
}

function ChangedKey({ q, answer, sent }: { q: HostKeyQuestion } & CardProps) {
  const [sure, setSure] = useState(false);
  return (
    <div className="prompt prompt-danger" role="alert">
      <h3><Icon name="warn" size={18} /> This server is not the one you trusted before</h3>
      <p>
        The key of {place(q)} has changed. If the server was reinstalled, that is expected. If not, <strong>someone may be intercepting your connection</strong>. Nothing has been sent yet.
      </p>
      <dl className="prints">
        {q.known.map((k) => <div key={k.fingerprint}><dt>Trusted before</dt><dd><code>{k.fingerprint}</code></dd></div>)}
        <div><dt>Offered now</dt><dd><code>{q.fingerprint}</code></dd></div>
      </dl>
      <Check checked={sure} onChange={setSure}>I have confirmed the new key with whoever runs this server</Check>
      <div className="row">
        <Button tone="primary" autoFocus disabled={sent} onClick={() => answer({ kind: "cancel" })}>Disconnect</Button>
        <Button tone="danger" disabled={!sure || sent} onClick={() => answer({ kind: "trust" })}>Replace the key and connect</Button>
      </div>
    </div>
  );
}

function Secrets({ q, keys, answer, sent }: { q: Exclude<Question, HostKeyQuestion>; keys?: Key[] } & CardProps) {
  const fields = q.kind === "interactive" ? q.fields : [{ label: q.kind === "password" ? "Password" : "Passphrase", visible: false }];
  const [values, setValues] = useState(() => fields.map(() => ""));
  const [remember, setRemember] = useState(false);
  const cord = q.kind === "passphrase" ? keys?.find((k) => k.name === q.keyName)?.cord : null;
  const title: ReactNode =
    q.kind === "passphrase" ? <>Unlock the key {q.keyName}</> : q.kind === "password" ? <>Password for {q.username} on {q.host}</> : q.name || <>{q.host} asks</>;
  const submit = () =>
    q.kind === "interactive" ? answer({ kind: "interactive", values, remember }) : answer({ kind: "secret", value: values[0], remember });
  const ready = !sent && values.some(Boolean);
  // Not a <form>: this card also appears inside the host editor, and forms cannot be nested.
  const enter = (e: KeyboardEvent) => {
    if (e.key !== "Enter" || !(e.target instanceof HTMLInputElement)) return;
    e.preventDefault();
    if (ready) submit();
  };
  return (
    <div className="prompt" role="group" aria-label="Sign in" onKeyDown={enter}>
      <h3>{q.kind === "passphrase" && <Jack cord={cord} state="plug" />}{title}</h3>
      {q.kind === "interactive" && q.instructions && <p className="server-text">{q.instructions}</p>}
      {q.kind === "passphrase" && <p>The key file is protected. The passphrase is used here and is not sent to the server.</p>}
      {q.reason && <p className="bad" role="alert">{q.reason}</p>}
      {fields.map((f, i) => (
        <Field key={i} label={f.label || "Answer"}>
          {(id) => <SecretInput id={id} visible={f.visible} value={values[i]} autoFocus={i === 0} onChange={(v) => setValues((old) => old.map((x, j) => (j === i ? v : x)))} />}
        </Field>
      ))}
      {q.canSave && <Check checked={remember} onChange={setRemember}>Save in {VAULT}</Check>}
      <div className="row">
        <Button tone="primary" disabled={!ready} onClick={submit}>{q.kind === "passphrase" ? "Unlock" : "Sign in"}</Button>
        <Button tone="ghost" disabled={sent} onClick={() => answer({ kind: "cancel" })}>Cancel</Button>
      </div>
    </div>
  );
}
