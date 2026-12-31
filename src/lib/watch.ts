// Keeps an eye on a server for the user: a GPU that becomes free, a disk that fills up, a program
// that ends. It reads the same numbers as the status page, only less often, and goes on while that
// page is closed.

import { list } from "./format";
import { get, set } from "./store";
import { start, stop } from "./tasks";
import { permit, tell } from "./tell";
import { memory } from "./text";
import type { Gpu, Stats } from "./types";
import { brief } from "../terminal/doing";

/** Seconds between two looks. */
const EVERY = 20;
/** A GPU also rests between two steps of the same work, so it has to be idle this many times in a row. */
const SURE = 4;
const GB = 1024 ** 3;
// The end-to-end tests cannot wait that long.
const pace = () => (import.meta.env.MODE !== "production" && (window as { watchEvery?: number }).watchEvery) || EVERY;

export interface Watched {
  pid: number;
  name: string;
  /** How long it had run when it was last seen. */
  secs: number;
}

export interface Watch {
  profileId: string;
  gpu: boolean;
  disk: boolean;
  programs: Watched[];
}

/** What was seen so far. */
export interface Seen {
  busy: Set<number>;
  idle: Map<number, number>;
  full: Set<string>;
  looks: number;
}

export const nothingSeen = (): Seen => ({ busy: new Set(), idle: new Map(), full: new Set(), looks: 0 });

export const isIdle = (g: Gpu) => g.percent !== null && g.percent <= 5 && (!g.memoryTotal || (g.memoryUsed ?? 0) / g.memoryTotal <= 0.1);
export const nearlyFull = (used: number, total: number) => total > 0 && (used / total >= 0.95 || (used / total >= 0.9 && total - used < 20 * GB));
const wants = (w: Watch) => w.gpu || w.disk || w.programs.length > 0;

/** Compares a reading with what the user wants to know. Changes `seen`. */
export function judge(host: string, w: Watch, seen: Seen, s: Stats): { notes: { title: string; body: string }[]; next: Watch } {
  const notes: { title: string; body: string }[] = [];
  const next = { ...w };
  for (const g of s.gpus) {
    if (!isIdle(g)) {
      seen.busy.add(g.index);
      seen.idle.delete(g.index);
    } else if (seen.busy.has(g.index)) seen.idle.set(g.index, (seen.idle.get(g.index) ?? 0) + 1);
  }
  const free = s.gpus.filter((g) => (seen.idle.get(g.index) ?? 0) >= SURE);
  if (w.gpu && free.length) {
    const spare = free[0].memoryTotal && ` with ${memory(free[0].memoryTotal - (free[0].memoryUsed ?? 0))} of memory`;
    notes.push({
      title: free.length > 1 ? `GPUs ${list(free.map((g) => String(g.index)))} on ${host} are free` : `GPU ${free[0].index} on ${host} is free`,
      body: `${free[0].name.replace(/^NVIDIA /, "")}${spare || ""}. Nothing has used it for a minute.`,
    });
    next.gpu = false;
    free.forEach((g) => (seen.busy.delete(g.index), seen.idle.delete(g.index)));
  }
  for (const d of s.disks) {
    if (!nearlyFull(d.used, d.total)) seen.full.delete(d.mount);
    else if (!seen.full.has(d.mount)) {
      seen.full.add(d.mount);
      // One that was full from the start is on the page the user has just looked at.
      if (w.disk && seen.looks > 0) notes.push({ title: `A disk on ${host} is nearly full`, body: `${d.mount} has ${memory(Math.max(0, d.total - d.used))} left of ${memory(d.total)}.` });
    }
  }
  if (s.programs) {
    next.programs = [];
    for (const p of w.programs) {
      // A lower time means that the number now belongs to another program.
      const now = s.programs.find((x) => x.pid === p.pid && x.secs >= p.secs - 5);
      if (now) next.programs.push({ ...p, secs: now.secs });
      else notes.push({ title: `${p.name} has ended`, body: `On ${host}, after ${lasted(p.secs)}.` });
    }
  }
  seen.looks++;
  return { notes, next };
}

function lasted(secs: number) {
  const m = Math.max(1, Math.round(secs / 60));
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

export const watchKey = (hostId: string) => `watch:${hostId}`;
const memories = new Map<string, Seen>();

const put = (hostId: string, w: Watch | null) =>
  set((s) => ({ watches: w ? { ...s.watches, [hostId]: w } : Object.fromEntries(Object.entries(s.watches).filter(([k]) => k !== hostId)) }));

export const watchOf = (hostId: string, profileId: string): Watch => get().watches[hostId] ?? { profileId, gpu: false, disk: false, programs: [] };

/** Changes what the user wants to know about a server, and starts or stops looking. */
export function wish(hostId: string, profileId: string, change: Partial<Watch>) {
  const before = get().watches[hostId];
  const w = { ...watchOf(hostId, profileId), ...change };
  if (!wants(w)) return unwatch(hostId);
  // What was seen of the GPUs before counts from now.
  if (!before || (w.gpu && !before.gpu)) memories.set(hostId, nothingSeen());
  put(hostId, w);
  if (before) return;
  void permit();
  void look(hostId);
}

export function unwatch(hostId: string) {
  put(hostId, null);
  memories.delete(hostId);
  stop(watchKey(hostId));
}

async function look(hostId: string) {
  const w = get().watches[hostId];
  if (!w) return;
  const name = () => get().snap?.hosts.find((h) => h.id === hostId)?.name ?? "the server";
  await start({
    key: watchKey(hostId), hostId, profileId: w.profileId, purpose: { kind: "stats", every: pace() }, keep: true,
    stats: (s) => {
      const now = get().watches[hostId];
      if (!now) return;
      const { notes, next } = judge(name(), now, memories.get(hostId) ?? nothingSeen(), s);
      for (const n of notes) void tell(n.title, n.body, `server ${hostId}`);
      if (wants(next)) put(hostId, next);
      else unwatch(hostId);
    },
    gone: (why) => {
      if (!get().watches[hostId]) return;
      put(hostId, null);
      memories.delete(hostId);
      void tell(`Patchbay no longer watches ${name()}`, why, `server ${hostId}`);
    },
  });
}

/** What a server is watched for, in words. */
export const reasons = (w: Watch) => [w.gpu && "a free GPU", w.disk && "a full disk", ...w.programs.map((p) => `the end of ${p.name}`)].filter((x): x is string => !!x);

export const nameOf = (command: string) => brief(command);
