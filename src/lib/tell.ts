// Tells the user about something they are not looking at.

import { ipc } from "./ipc";
import { SYSTEM, SYSTEM_SETTINGS } from "./platform";
import { attempt, get, saveSettings, toast } from "./store";

/** "ask" is before macOS has asked the user, which Windows never does, and "none" where there are no notifications. */
export type Allowed = "on" | "off" | "ask" | "none";

export const allowed = () => ipc.call<Allowed>("notifications").catch((): Allowed => "none");

/** What a click on a notification leads to: `pane <id>`, `server <host>` or `run <id>`. */
export const show = (about: string) => dispatchEvent(new CustomEvent("patchbay:about", { detail: about }));

/** With Patchbay in front this is a line in the window. Otherwise it is a notification of the system. */
export async function tell(title: string, body: string, about: string) {
  const shown = !document.hasFocus() && (await ipc.call<boolean>("notify", { title, body, about }).catch(() => false));
  if (!shown) toast(title, { hint: body, action: { label: "Show", run: () => show(about) } });
}

/** Has the system ask, because the user has just said that they want to be told. Explains what to do if it may not. */
export async function permit(): Promise<boolean> {
  const now = await allowed();
  if (now === "on" || now === "none") return true;
  if (now === "ask" && (await ipc.call<boolean>("allow_notifications").catch(() => false))) return true;
  toast(`${SYSTEM} does not let Patchbay show notifications.`, {
    hint: "You will see it here in the window only.",
    action: { label: `Open ${SYSTEM_SETTINGS}`, run: () => void attempt(ipc.call("open_notification_settings")) },
  });
  return false;
}

let offering = false;
/** Once, when the first long command is under way, and never again. */
export async function offer(what: string) {
  const s = get().snap?.settings;
  if (!s || s.tellOffered || offering || !document.hasFocus()) return;
  offering = true;
  if ((await allowed()) === "ask") {
    toast(`Want to know when ${what} is done?`, {
      hint: "Patchbay can tell you while you do something else. You can change this in Settings.",
      action: { label: "Tell me", run: () => void permit() },
    });
    saveSettings((x) => ({ ...x, tellOffered: true }));
  }
  offering = false;
}
