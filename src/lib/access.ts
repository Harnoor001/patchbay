import { attempt, get, refresh, set, toast, toastError } from "./store";
import { start } from "./tasks";
import type { Access, Holder, Host, Key } from "./types";

const SIDE_BY_SIDE = 4;
export const accessKey = (hostId: string) => `access:${hostId}`;

/** What was found on a host the last time, for the account it signs in to by default. */
export const reportOf = (h: Host, all: Access[]) => all.find((a) => a.hostId === h.id && a.profileId === h.defaultProfileId);

/** The key on this Mac that this is, if it is one of them. */
export const mine = (k: Holder, keys: Key[]) => keys.find((x) => x.fingerprint === k.fingerprint);

/** What to call it: my own name for it, or what is written beside it on the server. */
export const callIt = (k: Holder, keys: Key[]) => mine(k, keys)?.name ?? (k.comment || (k.authority ? "An authority without a name" : "A key without a name"));

/** Other people's keys first, because they are what one looks for. Then by when they were last used. */
export const inOrder = (all: Holder[], keys: Key[]) =>
  [...all].sort((a, b) => Number(!!mine(a, keys)) - Number(!!mine(b, keys)) || (b.lastUsed ?? 0) - (a.lastUsed ?? 0) || callIt(a, keys).localeCompare(callIt(b, keys)));

/** The hosts where a key has been seen. */
export const seenOn = (fingerprint: string, hosts: Host[], all: Access[]) => hosts.filter((h) => reportOf(h, all)?.keys.some((k) => k.fingerprint === fingerprint));

const look = (h: Host, change: { remove?: string; restore?: string } = {}) =>
  start({ key: accessKey(h.id), hostId: h.id, profileId: h.defaultProfileId, purpose: { kind: "access", ...change } });

export async function check(hosts: Host[]) {
  const queue = [...hosts];
  const worker = async () => {
    for (let h = queue.shift(); h; h = queue.shift()) await look(h);
  };
  await Promise.all(Array.from({ length: SIDE_BY_SIDE }, worker));
  await refresh();
}

/** Takes a key off these hosts, one after the other, and offers the way back. */
export async function removeKey(k: Holder, name: string, hosts: Host[]) {
  const gone: { h: Host; line: string }[] = [];
  for (const h of hosts) {
    const line = reportOf(h, get().snap?.access ?? [])?.keys.find((x) => x.fingerprint === k.fingerprint)?.line;
    const t = await look(h, { remove: k.fingerprint });
    if (t.byUser || t.error?.code === "cancelled") break;
    if (t.error) toastError(t.error);
    else if (line) gone.push({ h, line });
  }
  await refresh();
  if (!gone.length) return;
  const places = gone.length === 1 ? gone[0].h.name : `${gone.length} servers`;
  toast(`Removed ${name} from ${places}.`, {
    action: {
      label: "Undo",
      run: async () => {
        for (const { h, line } of gone) {
          const t = await look(h, { restore: line });
          if (t.error) toastError(t.error);
        }
        await refresh();
      },
    },
  });
}

/** Opens the page on one host, and looks if nobody has yet. */
export function openAccess(h: Host) {
  set((s) => ({ view: "access", palette: false, chosen: { ...s.chosen, access: h.id } }));
  if (!reportOf(h, get().snap?.access ?? [])) void attempt(check([h]));
}
