import { useEffect, useState } from "react";
import { PromptCard } from "../components/Connecting";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Acts, Address, Fact, Facts, Page } from "../components/Page";
import { Button, Dialog, Field, MenuButton, Segmented } from "../components/ui";
import { duration, plural } from "../lib/format";
import { address, byUse, defaultProfile, speaksSsh } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { COMPUTER } from "../lib/platform";
import { type Task, attempt, choose, get, refresh, set, toast, useStore } from "../lib/store";
import { forget, portKey, switchPort } from "../lib/tasks";
import type { AppError, Forward, ForwardKind, Host } from "../lib/types";

/** What programs usually listen on, so nobody has to remember the numbers. */
const USUAL = [
  { name: "Jupyter", port: 8888 },
  { name: "TensorBoard", port: 6006 },
  { name: "MLflow", port: 5000 },
  { name: "Ollama", port: 11434 },
  { name: "Grafana", port: 3000 },
  { name: "PostgreSQL", port: 5432 },
  { name: "MySQL", port: 3306 },
];
/** Things that are not web pages. */
const NO_PAGE = new Set([22, 3306, 5432, 6379, 27017]);

const there = (f: Forward) => (/^(localhost|127\.0\.0\.1|::1)$/.test(f.targetHost) ? "" : f.targetHost);

/** One sentence that says which way the traffic goes. */
export function sentence(f: Forward, host: string): string {
  if (f.kind === "dynamic") return `Programs that use the SOCKS proxy localhost:${f.listenPort} reach the network through ${host}`;
  const target = there(f);
  if (f.kind === "local") return `localhost:${f.listenPort} on this ${COMPUTER} leads to port ${f.targetPort} on ${target ? `${target}, through ${host}` : host}`;
  return `Port ${f.listenPort} on ${host} leads to port ${f.targetPort} on ${target || `this ${COMPUTER}`}`;
}

const nameOf = (f: Forward) => f.name || (f.kind === "dynamic" ? "SOCKS proxy" : `Port ${f.targetPort}`);
const isOn = (t?: Task) => !!t && (t.state !== "ended" || !!t.again);
const hasPage = (f: Forward) => f.kind === "local" && !NO_PAGE.has(f.targetPort);
const url = (f: Forward) => `http://localhost:${f.listenPort}`;
const browse = (f: Forward) => void attempt(ipc.call("open_url", { text: url(f) }));

export function Ports() {
  const snap = useStore((s) => s.snap)!;
  const tasks = useStore((s) => s.tasks);
  const picked = useStore((s) => s.chosen.ports);
  const groups = [...snap.hosts].sort(byUse).map((h) => ({ h, list: snap.forwards.filter((f) => f.hostId === h.id) })).filter((g) => g.list.length);
  const all = groups.flatMap((g) => g.list.map((f) => ({ f, h: g.h })));
  const current = all.find((x) => x.f.id === picked) ?? all[0];
  const add = <button type="button" className="strong" disabled={!snap.hosts.some(speaksSsh)} onClick={() => set({ portSheet: {} })}>New port</button>;
  return (
    <Page
      label="Ports"
      groups={groups.map(({ h, list }) => ({
        id: h.id,
        says: h.name,
        label: h.name,
        names: list.map((f) => {
          const t = tasks[portKey(f.id)];
          const said = saysState(t);
          return {
            id: f.id, name: nameOf(f), cord: snap.keys.find((k) => k.id === defaultProfile(h).keyId)?.cord, says: said ?? "Closed",
            state: t?.state === "on" ? "live" : isOn(t) ? "busy" : t?.error && t.error.code !== "cancelled" ? "failed" : "idle",
            note: f.kind === "remote" ? `Port ${f.listenPort} there` : `localhost:${f.listenPort}`, more: said ?? "Closed",
          };
        }),
      }))}
      chosen={current?.f.id}
      picked={picked === current?.f.id}
      onChoose={(id) => choose("ports", id)}
      onOpen={(id) => {
        const f = snap.forwards.find((x) => x.id === id);
        if (!isOn(tasks[portKey(id)])) switchPort(id, true);
        else if (f && hasPage(f)) browse(f);
      }}
      panel={current && <Details key={current.f.id} f={current.f} h={current.h} t={tasks[portKey(current.f.id)]} />}
      empty={!all.length ? (
        <div className="nothing">
          <h1>No ports yet</h1>
          <p>Open something that runs on a server, such as a notebook or a database, as if it ran on this {COMPUTER}. It stays open while you look at other things.</p>
          <div className="row"><Button tone="primary" disabled={!snap.hosts.some(speaksSsh)} onClick={() => set({ portSheet: {} })}>New port</Button></div>
          {!snap.hosts.length && <p>Add a host first.</p>}
        </div>
      ) : undefined}
      foot={add}
    />
  );
}

const saysState = (t?: Task) =>
  t?.prompts.length ? "Needs you" : t?.state === "connecting" ? "Opening" : t?.state === "on" ? (t.status?.open ? plural(t.status.open, "connection") : "Open") : t?.again ? "Trying again" : t?.error && t.error.code !== "cancelled" ? "Did not open" : null;

function Details({ f, h, t }: { f: Forward; h: Host; t?: Task }) {
  const keys = useStore((s) => s.snap!.keys);
  const on = isOn(t);
  const [, tick] = useState(0);
  useEffect(() => {
    if (!t?.again?.at) return;
    const i = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(i);
  }, [t?.again?.at]);
  const remove = () =>
    ask({
      title: `Delete ${nameOf(f)}?`,
      body: <p>{on ? "It is closed first. " : ""}Nothing changes on the server.</p>,
      action: "Delete port",
      danger: true,
      run: async () => {
        forget(portKey(f.id));
        if ((await attempt(ipc.call("delete_forward", { id: f.id }))).ok) await refresh();
      },
    });
  return (
    <>
      <Acts>
        <Button tone="primary" onClick={() => switchPort(f.id, !on)}>{on ? "Close port" : "Open port"}</Button>
        {t?.state === "on" && hasPage(f) && <Button onClick={() => browse(f)}>Open in browser</Button>}
        <MenuButton
          className="btn btn-plain"
          label={`More for ${nameOf(f)}`}
          right
          items={() => [
            { label: "Copy address", icon: "copy", run: () => void attempt(ipc.call("copy_text", { text: hasPage(f) ? url(f) : `localhost:${f.kind === "remote" ? f.targetPort : f.listenPort}` })).then((r) => r.ok && toast("Copied the address.")) },
            { label: "Edit\u2026", icon: "edit", run: () => set({ portSheet: { id: f.id } }) },
            "line",
            { label: "Delete\u2026", icon: "trash", danger: true, run: remove },
          ]}
        >
          More
        </MenuButton>
      </Acts>
      {t?.prompts.slice(0, 1).map((p) => <PromptCard key={p.id} id={p.id} q={p.question} keys={keys} />)}
      {t?.state === "ended" && t.error && t.error.code !== "cancelled" && (
        <div className="failure" role="alert">
          <h3>{t.error.message}</h3>
          <p>{t.again ? `Trying again in ${duration(Math.max(1000, t.again.at - Date.now()))}.` : t.error.hint}</p>
        </div>
      )}
      <p>{sentence(f, h.name)}.</p>
      <Facts>
        <Fact name="State"><span role="status">{saysState(t) ?? "Closed"}</span>{t?.status?.problem && <small className="bad">{t.status.problem}</small>}</Fact>
        <Fact name="Host"><button type="button" className="fact-btn" onClick={() => choose("hosts", h.id)}>{h.name}</button><small><Address>{address(defaultProfile(h))}</Address></small></Fact>
        {f.kind !== "remote" && <Fact name={`This ${COMPUTER}`}><code>localhost:{f.listenPort}</code></Fact>}
        {f.kind === "local" && <Fact name="Server"><code>{f.targetHost}:{f.targetPort}</code></Fact>}
        {f.kind === "remote" && <><Fact name="Server"><code>localhost:{f.listenPort}</code></Fact><Fact name={`This ${COMPUTER}`}><code>{f.targetHost}:{f.targetPort}</code></Fact></>}
      </Facts>
    </>
  );
}

const KINDS: { value: ForwardKind; label: string }[] = [
  { value: "local", label: `Server to ${COMPUTER}` },
  { value: "remote", label: `${COMPUTER} to server` },
  { value: "dynamic", label: "Proxy" },
];

export function PortSheet() {
  const sheet = useStore((s) => s.portSheet);
  return sheet ? <Form key={sheet.id ?? "new"} id={sheet.id} hostId={sheet.hostId} /> : null;
}

function Form({ id, hostId }: { id?: string; hostId?: string }) {
  const snap = useStore((s) => s.snap)!;
  const old = snap.forwards.find((f) => f.id === id);
  const hosts = snap.hosts.filter(speaksSsh).sort(byUse);
  const [f, setF] = useState<Forward>(old ?? { id: "", hostId: hostId ?? hosts[0]?.id ?? "", name: "", kind: "local", listenPort: 0, targetHost: "localhost", targetPort: 0, fromConfig: false });
  /** The two ends usually have the same number, so one follows the other until it is changed. */
  const [own, setOwn] = useState(!!old && old.listenPort !== old.targetPort);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const host = snap.hosts.find((h) => h.id === f.hostId);
  const edit = (c: Partial<Forward>) => {
    setError(null);
    setF((x) => ({ ...x, ...c }));
  };
  const number = (s: string) => Math.min(65535, Number(s.replace(/\D/g, "")) || 0);
  const target = (n: number) => edit({ targetPort: n, ...(own ? {} : { listenPort: n }) });
  const close = () => set({ portSheet: null });
  const same = snap.forwards.find((x) => x.id !== f.id && x.listenPort === f.listenPort && (f.kind === "remote" ? x.kind === "remote" && x.hostId === f.hostId : x.kind !== "remote"));
  const ready = !!host && f.listenPort > 0 && (f.kind === "dynamic" || f.targetPort > 0);
  const save = async (open: boolean) => {
    setBusy(true);
    try {
      const saved = await ipc.call<Forward>("save_forward", f);
      await refresh();
      close();
      choose("ports", saved.id);
      const running = get().tasks[portKey(saved.id)];
      if (open || (running && running.state !== "ended")) switchPort(saved.id, true);
    } catch (e) {
      setError(asError(e));
      setBusy(false);
    }
  };
  const mac = <Field label={f.kind === "dynamic" ? `Port for the proxy on this ${COMPUTER}` : `Port on this ${COMPUTER}`}>{(i) => <input id={i} className="input mono" inputMode="numeric" value={f.listenPort || ""} onChange={(e) => { setOwn(true); edit({ listenPort: number(e.target.value) }); }} />}</Field>;
  return (
    <Dialog
      title={old ? "Edit port" : "New port"}
      onClose={close}
      busy={busy}
      footer={<><Button onClick={() => void save(false)} disabled={!ready || busy}>Save</Button><Button tone="primary" disabled={!ready} busy={busy} onClick={() => void save(true)}>Save and open</Button></>}
    >
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (ready && !busy) void save(true); }}>
        <Field label="Host" wide>{(i) => <select id={i} className="input" value={f.hostId} onChange={(e) => edit({ hostId: e.target.value })}>{hosts.map((h) => <option key={h.id} value={h.id}>{h.name}</option>)}</select>}</Field>
        <Field label="Direction" wide>{() => <Segmented label="Direction" value={f.kind} options={KINDS} onChange={(kind) => edit({ kind, ...(kind === "dynamic" && !f.listenPort && { listenPort: 1080 }) })} />}</Field>
        {f.kind === "local" && (
          <>
            {!old && (
              <div className="usual field-wide" role="group" aria-label="Common programs">
                {USUAL.map((u) => <button key={u.port} type="button" aria-pressed={f.targetPort === u.port} onClick={() => { setOwn(false); edit({ name: u.name, targetPort: u.port, listenPort: u.port }); }}>{u.name}</button>)}
              </div>
            )}
            <Field label="Port on the server">{(i) => <input id={i} className="input mono" inputMode="numeric" value={f.targetPort || ""} placeholder="8888" onChange={(e) => target(number(e.target.value))} />}</Field>
            {mac}
            <Field label="Machine it runs on" hint="Leave this as localhost if it runs on the server itself." wide>{(i, d) => <input id={i} aria-describedby={d} className="input mono" value={f.targetHost} spellCheck={false} onChange={(e) => edit({ targetHost: e.target.value })} />}</Field>
          </>
        )}
        {f.kind === "remote" && (
          <>
            <Field label={`Port on this ${COMPUTER}`}>{(i) => <input id={i} className="input mono" inputMode="numeric" value={f.targetPort || ""} placeholder="3000" onChange={(e) => target(number(e.target.value))} />}</Field>
            <Field label="Port on the server">{(i) => <input id={i} className="input mono" inputMode="numeric" value={f.listenPort || ""} onChange={(e) => { setOwn(true); edit({ listenPort: number(e.target.value) }); }} />}</Field>
          </>
        )}
        {f.kind === "dynamic" && mac}
        <Field label="Name" wide>{(i) => <input id={i} className="input" value={f.name} maxLength={80} placeholder={f.kind === "dynamic" ? "SOCKS proxy" : "Jupyter"} onChange={(e) => edit({ name: e.target.value })} />}</Field>
        {ready && <p className="field-wide port-says"><Icon name="ports" size={15} /> {sentence(f, host.name)}.</p>}
        {same && <p className="field-wide warn">{same.name || "Another port"} uses {f.listenPort} too, so only one of them can be open at a time.</p>}
        {error && <div className="failure field-wide" role="alert"><h3>{error.message}</h3>{error.hint && <p>{error.hint}</p>}</div>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}
