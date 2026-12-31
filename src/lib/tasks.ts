// Work on a server that has no pane of its own. It carries on while the user looks elsewhere.

import { asError, ipc } from "./ipc";
import { Meter, placeOf, turn, waitAfter } from "./link";
import { type Run, type Task, get, set, toast, uid } from "./store";
import { duration, plural } from "./format";
import { tell } from "./tell";
import { plainText } from "./text";
import { brief } from "../terminal/doing";
import type { Host, Purpose, Stats } from "./types";

const MOST_OUTPUT = 400_000;
const retries = new Map<string, number>();

const patch = (key: string, id: string, f: (t: Task) => Partial<Task>) =>
  set((s) => (s.tasks[key]?.id === id ? { tasks: { ...s.tasks, [key]: { ...s.tasks[key], ...f(s.tasks[key]) } } } : s));

interface Work {
  key: string;
  hostId: string;
  profileId: string;
  purpose: Purpose;
  /** Try again by itself when the network drops. */
  keep?: boolean;
  stats?: (s: Stats) => void;
  /** It has stopped for good without the user wanting that. */
  gone?: (why: string) => void;
}

/** Starts it, replacing whatever ran under the same key. Resolves when it has ended. */
export async function start(w: Work, tries = 0): Promise<Task> {
  stop(w.key);
  const id = uid();
  const now = () => get().tasks[w.key];
  const task: Task = {
    id, hostId: w.hostId, state: "connecting", stage: null, prompts: [], error: null, output: "", exitStatus: null, byUser: false, status: null, installed: null,
    again: tries ? { tries, at: 0 } : null,
  };
  set((s) => ({ tasks: { ...s.tasks, [w.key]: task } }));
  const signedIn = await turn(placeOf(w));
  // It may have been stopped while waiting for its turn.
  if (now()?.id !== id || now().state === "ended") {
    signedIn();
    return now() ?? task;
  }
  const meter = new Meter(id);
  const text = new TextDecoder();
  const end = (t: Partial<Task>) => {
    signedIn();
    patch(w.key, id, () => ({ state: "ended", prompts: [], ...t }));
  };
  const ended = new Promise<void>((done) => {
    ipc
      .openSession(
        { sessionId: id, hostId: w.hostId, profileId: w.profileId, purpose: w.purpose, share: true, cols: 200, rows: 50 },
        (e) => {
          if (e.type === "stage") patch(w.key, id, () => ({ stage: e }));
          else if (e.type === "prompt") patch(w.key, id, (t) => ({ prompts: [...t.prompts, { id: e.id, question: e.question }] }));
          else if (e.type === "promptClosed") patch(w.key, id, (t) => ({ prompts: t.prompts.filter((p) => p.id !== e.id) }));
          else if (e.type === "notice") toast(e.message);
          else if (e.type === "stats") w.stats?.(e.stats);
          else if (e.type === "forward") patch(w.key, id, () => ({ status: e.status }));
          else if (e.type === "installed") patch(w.key, id, () => ({ installed: { added: e.added, removed: e.removed } }));
          else if (e.type === "connected") {
            signedIn();
            tries = 0;
            patch(w.key, id, () => ({ state: "on", prompts: [], again: null }));
          } else if (e.type === "closed") {
            end({ exitStatus: e.exitStatus, byUser: e.byUser, again: null });
            if (!e.byUser && now()?.id === id) w.gone?.("The server ended it.");
            done();
          } else if (e.type === "failed") {
            const wait = w.keep && (e.wasConnected || tries) && get().snap?.settings.autoReconnect ? waitAfter(e.error, tries) : null;
            end({ error: e.error, again: wait === null ? null : { tries, at: Date.now() + wait * 1000 } });
            if (wait !== null && now()?.id === id) retries.set(w.key, window.setTimeout(() => void start(w, tries + 1), wait * 1000));
            else if (now()?.id === id) w.gone?.(e.error.message);
            done();
          }
        },
        (b) => {
          meter.drawn(b.length);
          const more = text.decode(b, { stream: true });
          patch(w.key, id, (t) => ({ output: (t.output + more).slice(-MOST_OUTPUT) }));
        },
      )
      .catch((e) => {
        end({ error: asError(e) });
        w.gone?.(asError(e).message);
        done();
      });
  });
  await ended;
  return get().tasks[w.key] ?? task;
}

export function stop(key: string) {
  clearTimeout(retries.get(key));
  retries.delete(key);
  const t = get().tasks[key];
  if (!t) return;
  if (t.state === "ended") patch(key, t.id, () => ({ again: null }));
  else {
    void ipc.call("close_session", { id: t.id }).catch(() => {});
    patch(key, t.id, () => ({ state: "ended", byUser: true, prompts: [], again: null }));
  }
}

export function forget(key: string) {
  stop(key);
  set((s) => ({ tasks: Object.fromEntries(Object.entries(s.tasks).filter(([k]) => k !== key)) }));
}

// ---- ports ----

export const portKey = (id: string) => `port:${id}`;

export function switchPort(id: string, on: boolean) {
  const f = get().snap?.forwards.find((x) => x.id === id);
  const host = get().snap?.hosts.find((h) => h.id === f?.hostId);
  if (!on || !f || !host) return stop(portKey(id));
  void start({ key: portKey(id), hostId: host.id, profileId: host.defaultProfileId, purpose: { kind: "forward", id }, keep: true });
}

/** Ports that are open now, or would be if the network were there. */
export const openPorts = (tasks: Record<string, Task>) =>
  Object.entries(tasks).filter(([k, t]) => k.startsWith("port:") && (t.state !== "ended" || t.again)).length;

// ---- one command on several hosts ----

const SIDE_BY_SIDE = 8;
export const runKey = (run: string, host: string) => `run:${run}:${host}`;

export async function runOn(name: string, command: string, hosts: Host[]) {
  const run: Run = { id: uid(), name, command, at: Date.now(), hostIds: hosts.map((h) => h.id) };
  set((s) => {
    const kept = s.runs.slice(0, 9);
    const gone = s.runs.slice(9).map((r) => `run:${r.id}:`);
    return { runs: [run, ...kept], view: "commands", chosen: { ...s.chosen, commands: run.id }, tasks: Object.fromEntries(Object.entries(s.tasks).filter(([k]) => !gone.some((g) => k.startsWith(g)))) };
  });
  const queue = [...hosts];
  const worker = async () => {
    for (let h = queue.shift(); h; h = queue.shift()) {
      if (!get().runs.some((r) => r.id === run.id)) return;
      await start({ key: runKey(run.id, h.id), hostId: h.id, profileId: h.defaultProfileId, purpose: { kind: "run", command } });
    }
  };
  await Promise.all(Array.from({ length: SIDE_BY_SIDE }, worker));
  const { snap, tasks, view, runs, chosen } = get();
  const after = (snap?.settings.tellAfter ?? 0) * 1000;
  const took = Date.now() - run.at;
  if (!after || took < after || !runs.some((r) => r.id === run.id) || (document.hasFocus() && view === "commands" && chosen.commands === run.id)) return;
  const bad = hosts.filter((h) => {
    const t = tasks[runKey(run.id, h.id)];
    return !t || t.error || t.exitStatus !== 0;
  });
  const where = hosts.length === 1 ? hosts[0].name : plural(hosts.length, "server");
  void tell(`${name || brief(command)} ${bad.length ? "failed" : "is done"}`, bad.length && hosts.length > 1 ? `On ${bad.length} of ${where}, after ${duration(took)}.` : `On ${where}, after ${duration(took)}.`, `run ${run.id}`);
}

export function forgetRun(run: Run) {
  run.hostIds.forEach((h) => forget(runKey(run.id, h)));
  set((s) => ({ runs: s.runs.filter((r) => r.id !== run.id) }));
}

export const outputOf = (t: Task | undefined) => plainText(t?.output ?? "");
