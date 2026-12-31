import { type ReactNode, useCallback, useEffect, useMemo, useState } from "react";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Button, IconButton, MenuButton, cx } from "../components/ui";
import { duration, plural } from "../lib/format";
import { asError, ipc } from "../lib/ipc";
import { type Tab, attempt, toast, useStore } from "../lib/store";
import { memory } from "../lib/text";
import type { AppError, Container, Stats } from "../lib/types";
import { type Watch, isIdle, nameOf, wish } from "../lib/watch";
import { link, openPane } from "../terminal/sessions";

const NONE: Stats[] = [];
const FULL = 90;
/** Seconds between readings. */
const EVERY = 2;

/** How busy a server is, and what runs in its containers. */
export function Server({ tab, on }: { tab: Tab; on: boolean }) {
  const readings = useStore((s) => s.stats[tab.id] ?? NONE);
  const l = useMemo(() => link(tab.id), [tab.id]);
  useEffect(() => {
    if (on) l.wake();
  }, [on, l]);
  const watch = useStore((x) => x.watches[tab.hostId]);
  const s = readings.at(-1);
  if (!s) return <div className="server"><p className="muted">{tab.state === "connected" ? "Reading the first numbers" : ""}</p></div>;
  const change = (c: Partial<Watch>) => wish(tab.hostId, tab.profileId, c);
  const busyGpu = watch?.gpu || s.gpus.some((g) => !isIdle(g));
  const share = (used: number, total: number) => (total ? (100 * used) / total : 0);
  return (
    <div className={cx("server", tab.state !== "connected" && "stale")}>
      <section>
        <h2>Load</h2>
        <History readings={readings} />
        <dl className="meters">
          <Meter label="Processor" note={plural(s.cores, "core")} percent={s.cpu} value={s.cpu === null ? "" : `${Math.round(s.cpu)}%`} calm />
          <Meter label="Memory" note={memory(s.memoryTotal)} percent={share(s.memoryUsed, s.memoryTotal)} value={memory(s.memoryUsed)} />
          {s.swapTotal > 0 && s.swapUsed > 0 && <Meter label="Swap" note={memory(s.swapTotal)} percent={share(s.swapUsed, s.swapTotal)} value={memory(s.swapUsed)} />}
        </dl>
        <p className="server-facts">
          <span>Load average {s.load.map((n) => n.toFixed(2)).join(", ")}</span>
          {s.netIn !== null && s.netOut !== null && <span>Network {memory(s.netIn)}/s in, {memory(s.netOut)}/s out</span>}
          <span>Up for {duration(s.uptimeSecs * 1000)}</span>
        </p>
      </section>
      {!!s.programs?.length && (
        <section>
          <h2>Running</h2>
          <ul className="programs">
            {s.programs.slice(0, 6).map((p) => {
              const on = !!watch?.programs.some((x) => x.pid === p.pid);
              const name = nameOf(p.command);
              const others = (watch?.programs ?? []).filter((x) => x.pid !== p.pid);
              return (
                <li key={p.pid}>
                  <span className="grow"><strong title={p.command}>{name}</strong><small>For {duration(p.secs * 1000)}, {Math.round(p.percent)}% of a core</small></span>
                  <Tell on={on} label={`Tell me when ${name} ends`} text="Tell me when it ends" onChange={(yes) => change({ programs: yes ? [...others, { pid: p.pid, name, secs: p.secs }] : others })} />
                </li>
              );
            })}
          </ul>
        </section>
      )}
      {s.gpus.length > 0 && (
        <section>
          <h2 className="with-tell">{plural(s.gpus.length, "GPU")}{busyGpu && <Tell on={!!watch?.gpu} label="Tell me when a GPU is free" text={s.gpus.length === 1 ? "Tell me when it is free" : "Tell me when one is free"} onChange={(gpu) => change({ gpu })} />}</h2>
          <dl className="meters">
            {s.gpus.map((g) => (
              <div key={g.index} className="gpu">
                <Meter label={`${g.index}: ${g.name.replace(/^NVIDIA /, "")}`} note={g.degrees === null ? "" : `${Math.round(g.degrees)} \u00b0C`} percent={g.percent} value={g.percent === null ? "" : `${Math.round(g.percent)}%`} calm />
                {g.memoryUsed !== null && g.memoryTotal !== null && <Meter label="Memory" note={memory(g.memoryTotal)} percent={share(g.memoryUsed, g.memoryTotal)} value={memory(g.memoryUsed)} calm />}
              </div>
            ))}
          </dl>
        </section>
      )}
      {s.disks.length > 0 && (
        <section>
          <h2 className="with-tell">Disks<Tell on={!!watch?.disk} label="Tell me when a disk is nearly full" text="Tell me when one is nearly full" onChange={(disk) => change({ disk })} /></h2>
          <dl className="meters">
            {s.disks.map((d) => <Meter key={d.mount} label={d.mount} mono note={memory(d.total)} percent={share(d.used, d.total)} value={`${memory(Math.max(0, d.total - d.used))} free`} />)}
          </dl>
        </section>
      )}
      <Containers tab={tab} />
      {watch && <p className="muted">Patchbay keeps an eye on this while it is open, even if you close this page.</p>}
    </div>
  );
}

/** Switches one thing on that the user wants to be told about. */
function Tell({ on, text, label, onChange }: { on: boolean; text: string; label: string; onChange: (on: boolean) => void }) {
  return <button type="button" className={cx("tell", on && "tell-on")} aria-pressed={on} aria-label={label} onClick={() => onChange(!on)}><Icon name={on ? "check" : "bell"} size={13} />{on ? "You will be told" : text}</button>;
}

/** A processor at full speed is doing its job. A full disk is trouble. `calm` tells them apart. */
function Meter({ label, note, percent, value, mono, calm }: { label: string; note?: string; percent: number | null; value: string; mono?: boolean; calm?: boolean }) {
  const p = Math.max(0, Math.min(100, percent ?? 0));
  const full = !calm && p >= FULL;
  return (
    <div className={cx("meter", full && "meter-full")}>
      <dt className={cx(mono && "mono")}>{label}{note && <small>{note}</small>}</dt>
      <dd>
        {full && <Icon name="warn" size={13} />}
        {value}
      </dd>
      <div className="meter-track" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(p)} aria-valuetext={value || "Not known yet"}><i style={{ width: `${p}%` }} /></div>
    </div>
  );
}

function History({ readings }: { readings: Stats[] }) {
  const [at, setAt] = useState<number | null>(null);
  const values = readings.map((r) => r.cpu).filter((c): c is number => c !== null);
  const [w, h, most] = [300, 44, 60];
  if (values.length < 3) return <div className="history" aria-hidden />;
  const x = (i: number) => w - ((values.length - 1 - i) * w) / (most - 1);
  const y = (v: number) => h - 2 - (v / 100) * (h - 4);
  const line = values.map((v, i) => `${i ? "L" : "M"}${x(i).toFixed(1)} ${y(v).toFixed(1)}`).join("");
  const near = at === null ? null : Math.max(0, Math.min(values.length - 1, Math.round(values.length - 1 - ((w - at) * (most - 1)) / w)));
  return (
    <div className="history">
      <svg
        viewBox={`0 0 ${w} ${h}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={`Processor use over the last ${duration((values.length - 1) * EVERY * 1000)}, now ${Math.round(values.at(-1)!)}%`}
        onPointerMove={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setAt(((e.clientX - r.left) / r.width) * w);
        }}
        onPointerLeave={() => setAt(null)}
      >
        <path className="history-area" d={`${line}L${w} ${h}L${x(0)} ${h}Z`} />
        <path className="history-line" d={line} />
        {near !== null && <path className="history-at" d={`M${x(near)} 0V${h}`} />}
      </svg>
      {near !== null && <small>{Math.round(values[near])}%, {near === values.length - 1 ? "now" : `${duration((values.length - 1 - near) * EVERY * 1000)} ago`}</small>}
    </div>
  );
}

function Containers({ tab }: { tab: Tab }) {
  const [all, setAll] = useState<Container[] | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [looking, setLooking] = useState(false);
  const l = link(tab.id);
  const load = useCallback(async () => {
    setLooking(true);
    try {
      setAll(await ipc.call<Container[]>("containers", { id: l.live }));
      setError(null);
    } catch (e) {
      setError(asError(e));
    }
    setLooking(false);
  }, [l]);
  useEffect(() => {
    if (tab.state === "connected") void load();
  }, [tab.state, load]);
  const act = async (c: Container, action: "start" | "stop" | "restart") => {
    setBusy(c.id);
    const r = await attempt(ipc.call("container_action", { id: l.live, container: c.id, action }));
    if (r.ok) toast(`${{ start: "Started", stop: "Stopped", restart: "Restarted" }[action]} ${c.name}.`);
    await load();
    setBusy(null);
  };
  const enter = (c: Container, logs: boolean) => openPane({ ...tab, pane: { kind: "container", id: c.id, name: c.name, logs } });
  const row = (c: Container): ReactNode => (
    <li key={c.id} className={cx("container", !c.running && "off")}>
      <span className="grow">
        <strong>{c.name}</strong>
        <small>{c.image}</small>
        <small>{c.status}{c.ports && `, ${c.ports.replace(/0\.0\.0\.0:|\[::\]:/g, "").replace(/->/g, " to ")}`}</small>
      </span>
      {busy === c.id ? <span className="spinner" aria-label="Working" /> : c.running && <Button small onClick={() => enter(c, false)}>Open shell</Button>}
      <MenuButton
        className="icon-btn"
        label={`More for ${c.name}`}
        right
        disabled={busy === c.id}
        items={() => [
          { label: "Show log", icon: "log", run: () => enter(c, true) },
          "line",
          ...(c.running
            ? [
                { label: "Restart", icon: "reload" as const, run: () => void act(c, "restart") },
                {
                  label: "Stop\u2026", icon: "stop" as const, danger: true,
                  run: () => ask({ title: `Stop ${c.name}?`, body: <p>Whatever it does for others stops too, until someone starts it again.</p>, action: "Stop container", danger: true, run: () => act(c, "stop") }),
                },
              ]
            : [{ label: "Start", icon: "play" as const, run: () => void act(c, "start") }]),
        ]}
      />
    </li>
  );
  const missing = error?.code === "notFound";
  if (missing) return null;
  return (
    <section>
      <h2>Containers <IconButton icon="reload" size={14} label="Look for containers again" disabled={looking} onClick={() => void load()} /></h2>
      {error ? <p className="muted">{error.message} {error.hint}</p> : !all ? <p className="muted">Looking</p> : all.length ? <ul className="containers">{all.map(row)}</ul> : <p className="muted">Docker is there, but it has no containers.</p>}
    </section>
  );
}
