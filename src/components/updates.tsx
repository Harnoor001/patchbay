import { plural } from "../lib/format";
import { ipc } from "../lib/ipc";
import { attempt, get, toast } from "../lib/store";
import { openPorts } from "../lib/tasks";
import { ask } from "./Overlays";

export interface Release {
  version: string;
  url: string;
}

const DAY = 24 * 3600 * 1000;

/** Replaces the app with the new version and starts it. Says first what that interrupts. */
export function updateNow(r: Release, busy: (on: boolean) => void = () => {}) {
  const open = get().tabs.filter((t) => t.state !== "ended").length;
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

/** Mentions a newer version once a day, if the user wants that, and keeps quiet about everything else. */
export function watchForUpdates() {
  const look = async () => {
    if (get().snap?.settings.updates !== "on") return;
    const r = await ipc.call<Release | null>("check_updates").catch(() => null);
    if (!r) return;
    const page = () => void attempt(ipc.call("open_url", { text: r.url }));
    toast(`Patchbay ${r.version} is out.`, { action: get().snap?.canUpdate ? { label: "Update now", run: () => updateNow(r) } : { label: "See it on GitHub", run: page } });
  };
  void look();
  setInterval(() => void look(), DAY);
}
