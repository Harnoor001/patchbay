import { useState } from "react";
import { PromptCard } from "../components/Connecting";
import { Icon } from "../components/Icon";
import { Cursor } from "../components/Cursor";
import { ask } from "../components/Overlays";
import { Acts, type Name, Page } from "../components/Page";
import { Button, Check, CopyButton, Dialog, Field, cx } from "../components/ui";
import { ago, plural } from "../lib/format";
import { address, allTags, byUse, defaultProfile, speaksSsh } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { type Run, type Task, attempt, choose, refresh, set, useStore } from "../lib/store";
import { forgetRun, outputOf, runKey, runOn, stop } from "../lib/tasks";
import type { AppError, Host, SavedCommand } from "../lib/types";

const firstLine = (c: string) => c.trim().split("\n")[0];

export function Commands() {
  const snap = useStore((s) => s.snap)!;
  const runs = useStore((s) => s.runs);
  const tasks = useStore((s) => s.tasks);
  const picked = useStore((s) => s.chosen.commands);
  const saved = snap.commands.find((c) => c.id === picked) ?? (runs.some((r) => r.id === picked) ? undefined : (snap.commands[0] as SavedCommand | undefined));
  const run = saved ? undefined : (runs.find((r) => r.id === picked) ?? runs[0]);
  return (
    <Page
      label="Commands"
      wide
      groups={[
        ...(snap.commands.length ? [{ id: "saved", label: runs.length ? "Saved" : undefined, says: "Saved commands", names: snap.commands.map((c): Name => ({ id: c.id, name: c.name, state: null })) }] : []),
        ...(runs.length ? [{ id: "runs", label: "Results", says: "Results", names: runs.map((r): Name => {
          const { busy, bad, says } = outcome(r, tasks);
          return { id: r.id, name: r.name || firstLine(r.command), state: busy ? "busy" : bad ? "failed" : "live", says };
        }) }] : []),
      ]}
      chosen={(saved ?? run)?.id}
      picked={picked === (saved ?? run)?.id}
      onChoose={(id) => choose("commands", id)}
      onOpen={(id) => {
        const c = snap.commands.find((x) => x.id === id);
        if (c) set({ runSheet: { name: c.name, command: c.command } });
      }}
      panel={saved ? <Saved key={saved.id} c={saved} /> : run && <Results key={run.id} run={run} />}
      empty={!snap.commands.length && !runs.length ? (
        <div className="nothing">
          <h1>No saved commands</h1>
          <p>Keep the ones you type often. In a terminal, pick one under Commands and it is typed for you. From here, run one on several hosts at once.</p>
          <div className="row"><Button tone="primary" onClick={() => set({ commandSheet: {} })}>Save a command</Button></div>
        </div>
      ) : undefined}
      foot={
        <>
          <button type="button" onClick={() => set({ commandSheet: {} })}>Save a command</button>
          <button type="button" className="strong" disabled={!snap.hosts.some(speaksSsh)} onClick={() => set({ runSheet: { name: "", command: "" } })}>Run on hosts</button>
        </>
      }
    />
  );
}

function Saved({ c }: { c: SavedCommand }) {
  const remove = () =>
    ask({ title: `Delete ${c.name}?`, body: <p>The saved command is removed from Patchbay.</p>, action: "Delete command", danger: true, run: async () => { if ((await attempt(ipc.call("delete_command", { id: c.id }))).ok) await refresh(); } });
  return (
    <>
      <Acts>
        <Button tone="primary" onClick={() => set({ runSheet: { name: c.name, command: c.command } })}>Run on hosts</Button>
        <CopyButton icon={null} copy={async () => (await attempt(ipc.call("copy_text", { text: c.command }))).ok}>Copy</CopyButton>
        <Button onClick={() => set({ commandSheet: { id: c.id } })}>Edit</Button>
        <Button onClick={remove}>Delete</Button>
      </Acts>
      <pre className="command-text">{c.command}</pre>
      <p className="muted">In a terminal it is under Commands at the bottom, and it is typed for you to look at before you press Return.</p>
    </>
  );
}

const verdict = (t?: Task) => {
  if (!t) return "Waiting";
  if (t.state === "connecting") return t.prompts.length ? "Needs you" : "Signing in";
  if (t.state === "on") return "Running";
  if (t.byUser) return "Stopped";
  if (t.error) return "Failed";
  return t.exitStatus ? `Ended with status ${t.exitStatus}` : "Finished";
};

function outcome(run: Run, tasks: Record<string, Task>) {
  const all = run.hostIds.map((id) => tasks[runKey(run.id, id)] as Task | undefined);
  const busy = all.filter((t) => t?.state !== "ended").length;
  const bad = all.filter((t) => t?.state === "ended" && !t.byUser && (t.error || t.exitStatus)).length;
  const hosts = plural(all.length, "host");
  return { busy, bad, says: busy ? `${all.length - busy} of ${hosts} done` : bad ? `${bad} of ${hosts} had trouble` : `Finished on ${hosts}` };
}

function Results({ run }: { run: Run }) {
  const snap = useStore((s) => s.snap)!;
  const tasks = useStore((s) => s.tasks);
  const { busy, says } = outcome(run, tasks);
  const hosts = run.hostIds.map((id) => ({ id, host: snap.hosts.find((h) => h.id === id) }));
  return (
    <>
      <Acts>
        {busy > 0 ? (
          <Button tone="primary" onClick={() => run.hostIds.forEach((h) => stop(runKey(run.id, h)))}>Stop</Button>
        ) : (
          <Button tone="primary" onClick={() => void runOn(run.name, run.command, hosts.flatMap((x) => x.host ?? []))}>Run again</Button>
        )}
        <Button onClick={() => forgetRun(run)}>Clear</Button>
      </Acts>
      <pre className="command-text">{run.command}</pre>
      <p className="muted" role="status">{says}, {ago(run.at).toLowerCase()}</p>
      <ul>{hosts.map((x) => <Result key={x.id} host={x.host} t={tasks[runKey(run.id, x.id)]} alone={hosts.length === 1} />)}</ul>
    </>
  );
}

function Result({ host, t, alone }: { host?: Host; t?: Task; alone: boolean }) {
  const keys = useStore((s) => s.snap!.keys);
  const [open, setOpen] = useState(alone);
  const bad = t?.state === "ended" && !t.byUser && !!(t.error || t.exitStatus);
  const text = outputOf(t);
  const last = text.trimEnd().split("\n").at(-1) ?? "";
  return (
    <li className={cx("result", bad && "result-bad")}>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        <strong>{host?.name ?? "Deleted host"}<Cursor cord={host && keys.find((k) => k.id === defaultProfile(host).keyId)?.cord} state={bad ? "failed" : t?.state === "ended" ? "live" : t ? "busy" : "idle"} /></strong>
        <code>{!open && (t?.error?.message ?? last)}</code>
        <small className={cx(bad && "bad")}>{verdict(t)}</small>
        <Icon name={open ? "down" : "right"} size={14} />
      </button>
      {t?.prompts.slice(0, 1).map((p) => <PromptCard key={p.id} id={p.id} q={p.question} keys={keys} />)}
      {open && (
        <div className="result-body">
          {t?.error && <p className="bad">{t.error.message} {t.error.hint}</p>}
          {text ? <pre tabIndex={0} aria-label={`Output from ${host?.name}`}>{text}</pre> : t?.state === "ended" && !t.error && <p className="muted">It printed nothing.</p>}
          {text && <CopyButton small tone="ghost" copy={async () => (await attempt(ipc.call("copy_text", { text }))).ok}>Copy output</CopyButton>}
        </div>
      )}
    </li>
  );
}

export function CommandSheet() {
  const sheet = useStore((s) => s.commandSheet);
  return sheet ? <Edit key={sheet.id ?? "new"} id={sheet.id} text={sheet.command} /> : null;
}

function Edit({ id, text }: { id?: string; text?: string }) {
  const old = useStore((s) => s.snap!.commands.find((c) => c.id === id));
  const [c, setC] = useState<SavedCommand>(old ?? { id: "", name: "", command: text ?? "" });
  const [error, setError] = useState<AppError | null>(null);
  const close = () => set({ commandSheet: null });
  const save = async () => {
    try {
      await ipc.call("save_command", c);
      await refresh();
      close();
    } catch (e) {
      setError(asError(e));
    }
  };
  return (
    <Dialog title={old ? "Edit command" : "Save a command"} onClose={close} footer={<><Button onClick={close}>Cancel</Button><Button tone="primary" disabled={!c.command.trim()} onClick={save}>Save</Button></>}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (c.command.trim()) void save(); }}>
        <Field label="Command" hint="Saved as plain text, so leave passwords out of it." wide>{(i, d) => <textarea id={i} aria-describedby={d} className="input mono" rows={3} value={c.command} placeholder="squeue --me" spellCheck={false} onChange={(e) => setC({ ...c, command: e.target.value })} />}</Field>
        <Field label="Name" error={error?.message} wide>{(i) => <input id={i} className="input" value={c.name} maxLength={80} placeholder="My jobs" onChange={(e) => setC({ ...c, name: e.target.value })} />}</Field>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

export function RunSheet() {
  const sheet = useStore((s) => s.runSheet);
  return sheet ? <Choose {...sheet} /> : null;
}

function Choose({ name, command, hostIds }: { name: string; command: string; hostIds?: string[] }) {
  const snap = useStore((s) => s.snap)!;
  const hosts = snap.hosts.filter(speaksSsh).sort(byUse);
  const [text, setText] = useState(command);
  const [on, setOn] = useState(new Set(hostIds ?? []));
  const close = () => set({ runSheet: null });
  const flip = (ids: string[]) => {
    const all = ids.every((i) => on.has(i));
    const next = new Set(on);
    ids.forEach((i) => (all ? next.delete(i) : next.add(i)));
    setOn(next);
  };
  const sets = [
    ...(hosts.length > 1 ? [{ name: "All hosts", ids: hosts.map((h) => h.id) }] : []),
    ...snap.workspaces.map((w) => ({ name: w.name, ids: hosts.filter((h) => h.workspaceId === w.id).map((h) => h.id) })),
    ...allTags(hosts).map((t) => ({ name: t, ids: hosts.filter((h) => h.tags.includes(t)).map((h) => h.id) })),
  ].filter((s) => s.ids.length);
  const go = () => {
    close();
    void runOn(text === command ? name : "", text.trim(), hosts.filter((h) => on.has(h.id)));
  };
  return (
    <Dialog
      title={name ? `Run ${name}` : "Run a command"}
      onClose={close}
      footer={<><Button onClick={close}>Cancel</Button><Button tone="primary" icon="play" disabled={!on.size || !text.trim()} onClick={go}>{on.size ? `Run on ${plural(on.size, "host")}` : "Run"}</Button></>}
    >
      <div className="form">
        <Field label="Command" hint="It runs without a terminal, so it cannot ask you anything." wide>{(i, d) => <textarea id={i} aria-describedby={d} className="input mono" rows={2} value={text} placeholder="df -h /data" spellCheck={false} onChange={(e) => setText(e.target.value)} />}</Field>
        <div className="field field-wide">
          <span className="label">Hosts</span>
          {sets.length > 0 && <div className="usual" role="group" aria-label="Choose several">{sets.map((s) => <button key={s.name} type="button" aria-pressed={s.ids.every((i) => on.has(i))} onClick={() => flip(s.ids)}>{s.name}</button>)}</div>}
          <ul className="run-hosts">
            {hosts.map((h) => (
              <li key={h.id}>
                <Check checked={on.has(h.id)} onChange={() => flip([h.id])}><strong>{h.name}</strong> <small>{address(defaultProfile(h))}</small></Check>
              </li>
            ))}
          </ul>
        </div>
      </div>
    </Dialog>
  );
}
