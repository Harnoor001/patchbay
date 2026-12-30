import { useState } from "react";
import { PromptCard } from "../components/Connecting";
import { Icon } from "../components/Icon";
import { Jack } from "../components/Jack";
import { ask } from "../components/Overlays";
import { Button, Check, CopyButton, Dialog, Field, IconButton, MenuButton, cx } from "../components/ui";
import { ago, plural } from "../lib/format";
import { address, allTags, byUse, defaultProfile } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { type Run, type Task, attempt, refresh, set, useStore } from "../lib/store";
import { forgetRun, outputOf, runKey, runOn, stop } from "../lib/tasks";
import type { AppError, Host, SavedCommand } from "../lib/types";

export function Commands() {
  const snap = useStore((s) => s.snap)!;
  const runs = useStore((s) => s.runs);
  return (
    <div className="page">
      <header className="page-head" data-tauri-drag-region="deep">
        <h1>Commands</h1>
        <div className="row">
          <Button icon="plus" onClick={() => set({ commandSheet: {} })}>Save a command</Button>
          <Button tone="primary" icon="play" disabled={!snap.hosts.length} onClick={() => set({ runSheet: { name: "", command: "" } })}>Run on hosts</Button>
        </div>
      </header>
      {!snap.commands.length && !runs.length ? (
        <div className="empty">
          <h2>No saved commands</h2>
          <p>Keep the ones you type often. In a terminal, pick one under Commands and it is typed for you. From here, run one on several hosts at once.</p>
          <Button tone="primary" icon="plus" onClick={() => set({ commandSheet: {} })}>Save a command</Button>
        </div>
      ) : (
        <>
          {snap.commands.length > 0 && <ul className="commands">{snap.commands.map((c) => <Saved key={c.id} c={c} />)}</ul>}
          {runs.map((r) => <Results key={r.id} run={r} />)}
        </>
      )}
    </div>
  );
}

function Saved({ c }: { c: SavedCommand }) {
  return (
    <li>
      <span className="grow"><strong>{c.name}</strong><code>{c.command}</code></span>
      <Button small icon="play" onClick={() => set({ runSheet: { name: c.name, command: c.command } })}>Run on hosts</Button>
      <MenuButton
        className="icon-btn"
        label={`More for ${c.name}`}
        right
        items={() => [
          { label: "Edit\u2026", icon: "edit", run: () => set({ commandSheet: { id: c.id } }) },
          { label: "Copy", icon: "copy", run: () => void attempt(ipc.call("copy_text", { text: c.command })) },
          "line",
          {
            label: "Delete\u2026", icon: "trash", danger: true,
            run: () => ask({ title: `Delete ${c.name}?`, body: <p>The saved command is removed from Patchbay.</p>, action: "Delete command", danger: true, run: async () => { if ((await attempt(ipc.call("delete_command", { id: c.id }))).ok) await refresh(); } }),
          },
        ]}
      />
    </li>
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

function Results({ run }: { run: Run }) {
  const snap = useStore((s) => s.snap)!;
  const tasks = useStore((s) => s.tasks);
  const all = run.hostIds.map((id) => ({ id, host: snap.hosts.find((h) => h.id === id), t: tasks[runKey(run.id, id)] as Task | undefined }));
  const busy = all.filter((x) => !x.t || x.t.state !== "ended");
  const bad = all.filter((x) => x.t?.state === "ended" && !x.t.byUser && (x.t.error || x.t.exitStatus));
  return (
    <section className="run">
      <header>
        <span className="grow">
          <h2>{run.name || run.command.split("\n")[0]}</h2>
          <small role="status">{busy.length ? `${all.length - busy.length} of ${plural(all.length, "host")} done` : bad.length ? `${bad.length} of ${plural(all.length, "host")} had trouble` : `Finished on ${plural(all.length, "host")}`}, {ago(run.at).toLowerCase()}</small>
        </span>
        {busy.length > 0 ? (
          <Button small icon="stop" onClick={() => { run.hostIds.forEach((h) => stop(runKey(run.id, h))); }}>Stop</Button>
        ) : (
          <Button small icon="reload" onClick={() => void runOn(run.name, run.command, all.flatMap((x) => x.host ?? []))}>Run again</Button>
        )}
        <IconButton icon="close" label="Clear these results" onClick={() => forgetRun(run)} />
      </header>
      {(run.name || run.command.includes("\n")) && <pre className="run-command">{run.command}</pre>}
      <ul>{all.map((x) => <Result key={x.id} host={x.host} t={x.t} alone={all.length === 1} />)}</ul>
    </section>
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
        <Jack size={16} cord={host && keys.find((k) => k.id === defaultProfile(host).keyId)?.cord} state={bad ? "failed" : t?.state === "ended" ? "live" : t ? "busy" : "idle"} />
        <strong>{host?.name ?? "Deleted host"}</strong>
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
  const hosts = [...snap.hosts].sort(byUse);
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
