// What every kind of connection has in common: taking turns to sign in, trying again after the
// network drops, and telling the engine how much output has been dealt with.

import { ipc } from "./ipc";
import type { AppError } from "./types";

const turns = new Map<string, Promise<void>>();

/**
 * One sign-in at a time for each place. Whatever opens next can then share the connection,
 * instead of asking for the same password twice. Call the result once signed in, or given up.
 */
export async function turn(place: string): Promise<() => void> {
  const before = turns.get(place) ?? Promise.resolve();
  let done!: () => void;
  const mine = new Promise<void>((r) => (done = r));
  turns.set(place, before.then(() => mine));
  await before;
  return done;
}

export const placeOf = (t: { hostId: string; profileId: string; keyId?: string }) => `${t.hostId} ${t.profileId} ${t.keyId ?? ""}`;

/** Trouble that tends to pass by itself. A wrong password or an unknown server is not on the list. */
const PASSING = new Set(["connectionLost", "dns", "refused", "timeout", "unreachable", "jumpFailed"]);
const WAITS = [1, 2, 5, 10, 20, 30];
const MOST_TRIES = 45;

/** Seconds until another try makes sense, or null to leave it to the user. */
export function waitAfter(e: AppError, tries: number): number | null {
  if (!PASSING.has(e.code) || tries >= MOST_TRIES) return null;
  return WAITS[tries] ?? 60;
}

/** Reports drawn output back, so the engine can hold a flood at the server. */
export class Meter {
  private total = 0;
  private timer = 0;
  constructor(private id: string) {}
  drawn(n: number) {
    this.total += n;
    if (this.total > 128 * 1024) this.flush();
    else this.timer ||= window.setTimeout(() => this.flush(), 60);
  }
  private flush() {
    clearTimeout(this.timer);
    this.timer = 0;
    if (this.total) void ipc.call("drawn", { id: this.id, bytes: this.total }).catch(() => {});
    this.total = 0;
  }
}
