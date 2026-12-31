import { Fragment, type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from "react";
import type { Answer, Key, Question, SessionEvent, Stage } from "../lib/types";
import { arrive } from "../lib/glide";
import { ipc } from "../lib/ipc";
import { VAULT } from "../lib/platform";
import { attempt } from "../lib/store";
import { Icon } from "./Icon";
import { Cursor } from "./Cursor";
import { Button, Check, Field, SecretInput } from "./ui";

const STAGES: Record<Stage, string> = {
  resolving: "Finding the address",
  connecting: "Connecting",
  verifying: "Checking the server\u2019s identity",
  authenticating: "Signing in",
  openingShell: "Opening the shell",
};

export const stageSays = (s: Stage, files: boolean) => (files && s === "openingShell" ? "Opening the files" : STAGES[s]);

type StageEvent = Extract<SessionEvent, { type: "stage" }>;

/** The way there: each jump host, then the server itself. The cursor climbs at the one that is being reached. */
export function Route({ stage, names, cord, state }: { stage: Omit<StageEvent, "type"> | null; names: string[]; cord?: number | null; state: "busy" | "failed" }) {
  const at = (stage?.hop ?? 1) - 1;
  const last = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => arrive(last.current), []);
  return (
    <ol className="route">
      {names.map((n, i) => {
        const s = i < at ? "done" : i > at ? "wait" : state;
        return (
          <li key={i} className={s}>
            <span ref={i === names.length - 1 ? last : undefined}>{n}</span>
            <Cursor cord={cord} state={s === "done" ? "live" : s === "wait" ? "idle" : s} />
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
  if (q.kind === "hostKey" || q.kind === "certificate") return (q.kind === "hostKey" ? q.status === "changed" : q.known) ? <Changed q={q} {...props} /> : <NewServer q={q} {...props} />;
  return <Secrets q={q} keys={keys} {...props} />;
}

/** Whether this is really the server it says it is. */
type Identity = Extract<Question, { kind: "hostKey" | "certificate" }>;
interface CardProps {
  answer: (a: Answer) => void;
  sent: boolean;
}

/** A long line of bytes, which only wraps between two of them. */
export const Print = ({ of }: { of: string }) => <code>{of.split(/(?<=:)/).map((x, i) => <Fragment key={i}>{x}<wbr /></Fragment>)}</code>;

const keyKind = (a: string) => ({ "ssh-ed25519": "Ed25519", "ssh-rsa": "RSA" })[a] ?? (a.startsWith("ecdsa") ? "ECDSA" : a);
const place = (q: Identity) => ((q.kind === "hostKey" ? [22] : [21, 990]).includes(q.port) ? q.host : `${q.host}, port ${q.port}`);

function NewServer({ q, answer, sent }: { q: Identity } & CardProps) {
  const cert = q.kind === "certificate";
  return (
    <div className="prompt" role="group" aria-label="Server identity">
      <h3>{cert ? "The certificate of this server cannot be checked" : q.status === "otherTypes" ? "This server has a new kind of key" : "First time connecting to this server"}</h3>
      <p>
        {cert
          ? `${q.why} That is common, because many servers make their own. To be sure ${place(q)} is the right machine, compare this fingerprint with one from whoever runs it. Your password has not been sent yet.`
          : q.status === "otherTypes"
          ? `You already trust ${place(q)}, but with a different type of key. That can happen after an update. If you did not expect it, check with whoever runs the server.`
          : `Patchbay has not seen ${place(q)} before. To be sure it is the right machine, compare this fingerprint with one from whoever runs it.`}
      </p>
      <dl className="prints"><div><dt>{cert ? "SHA-256" : keyKind(q.algorithm)}</dt><dd><Print of={q.fingerprint} /></dd></div></dl>
      <div className="row">
        <Button tone="primary" autoFocus disabled={sent} onClick={() => answer({ kind: "trust" })}>Trust and connect</Button>
        <Button disabled={sent} onClick={() => answer({ kind: "trustOnce" })}>Just this once</Button>
        <Button tone="ghost" disabled={sent} onClick={() => answer({ kind: "cancel" })}>Cancel</Button>
      </div>
    </div>
  );
}

function Changed({ q, answer, sent }: { q: Identity } & CardProps) {
  const [sure, setSure] = useState(false);
  const cert = q.kind === "certificate";
  const what = cert ? "certificate" : "key";
  const known = cert ? [q.known!] : q.known.map((k) => k.fingerprint);
  return (
    <div className="prompt prompt-danger" role="alert">
      <h3><Icon name="warn" size={18} /> This server is not the one you trusted before</h3>
      <p>
        The {what} of {place(q)} has changed. If the server was reinstalled{cert && " or its certificate renewed"}, that is expected. If not, <strong>someone may be intercepting your connection</strong>. Nothing has been sent yet.
      </p>
      <dl className="prints">
        {known.map((k) => <div key={k}><dt>Trusted before</dt><dd><Print of={k} /></dd></div>)}
        <div><dt>Offered now</dt><dd><Print of={q.fingerprint} /></dd></div>
      </dl>
      <Check checked={sure} onChange={setSure}>I have confirmed the new {what} with whoever runs this server</Check>
      <div className="row">
        <Button tone="primary" autoFocus disabled={sent} onClick={() => answer({ kind: "cancel" })}>Disconnect</Button>
        <Button tone="danger" disabled={!sure || sent} onClick={() => answer({ kind: "trust" })}>Replace the {what} and connect</Button>
      </div>
    </div>
  );
}

function Secrets({ q, keys, answer, sent }: { q: Exclude<Question, Identity>; keys?: Key[] } & CardProps) {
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
      <h3><span>{title}{q.kind === "passphrase" && <Cursor cord={cord} state="live" />}</span></h3>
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
