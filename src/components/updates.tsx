import { plural } from "../lib/format";
import { ipc } from "../lib/ipc";
import { attempt, choose, get, openSessions, set, toast } from "../lib/store";
import { openPorts } from "../lib/tasks";
import type { Release } from "../lib/types";
import { ask } from "./Overlays";

const HOUR = 3600 * 1000;
const DAY = 24 * HOUR;

/** Replaces the app with the new version and starts it. Says first what that interrupts. */
export function updateNow(r: Release, busy: (on: boolean) => void = () => {}) {
  const open = openSessions(get().tabs);
  const ports = openPorts(get().tasks);
  const what = [open && plural(open, "open session"), ports && plural(ports, "open port")].filter(Boolean).join(" and ");
  const run = async () => {
    busy(true);
    toast(`Downloading Patchbay ${r.version}. It restarts by itself.`);
    // Comes back only if something went wrong, and then the reason is shown.
    await attempt(ipc.call("update_now"));
    busy(false);
  };
  if (!what) return void run();
  ask({
    title: `Update to Patchbay ${r.version}?`,
    body: <p>Patchbay restarts, which closes {what}. Programs running there will stop, unless they run inside tmux or screen.</p>,
    action: "Update and restart",
    run: () => void run(),
  });
}

/** Asks GitHub now. What it answers is shown in the bar at the top until the app is updated. */
export async function lookForUpdate(): Promise<Release | null> {
  const newer = await ipc.call<Release | null>("check_updates");
  set({ newer });
  return newer;
}

let looked = 0;
/** The daily look, if the user wants one. It keeps quiet when there is nothing new or no network. */
export async function lookToday() {
  if (get().snap?.settings.updates !== "on" || Date.now() - looked < DAY) return;
  const known = get().newer?.version;
  const r = await lookForUpdate().catch(() => undefined);
  if (r !== undefined) looked = Date.now();
  if (r && r.version !== known) toast(`Patchbay ${r.version} is out.`, { action: { label: "Show", run: () => choose("settings", "updates") } });
}

/** Every hour, because a computer that slept through the day would miss a daily one. */
export function watchForUpdates() {
  void lookToday();
  setInterval(() => void lookToday(), HOUR);
}
