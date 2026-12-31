// Copying from one list of files to another, and dragging them there.

import type { PointerEvent } from "react";
import { link } from "../terminal/sessions";
import { ipc } from "./ipc";
import { panes } from "./layout";
import { COMPUTER, HERE } from "./platform";
import { type OnConflict, type Tab, attempt, get, set } from "./store";
import type { Snapshot, Transfer } from "./types";

export const baseName = (p: string) => p.replace(/\/+$/, "").split("/").at(-1) || "/";
export const within = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

/** What the user calls the place a list shows. */
export function placeName(t: Tab, snap: Snapshot | null = get().snap): string {
  if (!t.hostId) return HERE;
  const name = snap?.hosts.find((h) => h.id === t.hostId)?.name ?? "Deleted host";
  return t.pane.kind === "files" && t.pane.as ? `${name} as ${t.pane.as.user}` : name;
}
/** The same in the middle of a sentence. */
export const inPlace = (name: string) => (name === HERE || !name ? `this ${COMPUTER}` : name);

export const isBusy = (t: Transfer) => t.state === "running" || t.state === "counting";

/** The other list on screen, if there is exactly one place to copy to. */
export function across(t: Tab, s = get()): Tab | undefined {
  if (t.group === "left" || t.group === "right") return s.tabs.find((x) => x.group === (t.group === "left" ? "right" : "left"));
  const g = s.groups.find((x) => x.id === t.group);
  return g && panes(g.layout).map((id) => s.tabs.find((x) => x.id === id)).find((x) => x && x.id !== t.id && x.pane.kind === "files");
}

type Answer = null | { conflicts: string[]; token?: string } | { transfer: string };

/** Copies into `dir` of another list. Whatever is already there is asked about first. */
export async function copyAcross(from: Tab, paths: string[], to: Tab, dir: string, onConflict: OnConflict = "ask"): Promise<void> {
  if (!paths.length) return;
  const r = await attempt(ipc.call<Answer>("files_copy", { id: link(from.id).live, paths, to: link(to.id).live, dir, onConflict }));
  if (r.ok && r.value && "conflicts" in r.value) {
    set({ clash: { names: r.value.conflicts, folder: baseName(dir), go: (how) => void copyAcross(from, paths, to, dir, how) } });
  }
}

/** Sends files from a system dialog, or ones that were dropped, which have a `token`. */
export async function upload(to: Tab, dir: string, o: { token?: string; folders?: boolean } = {}, onConflict: OnConflict = "ask"): Promise<void> {
  const r = await attempt(ipc.call<Answer>("files_upload", { id: link(to.id).live, dir, onConflict, ...o }));
  if (r.ok && r.value && "conflicts" in r.value) {
    const { conflicts, token } = r.value;
    set({ clash: { names: conflicts, folder: baseName(dir), go: (how) => void upload(to, dir, { token }, how) } });
  }
}

/** The list at a point of the window, and the folder in it. Only lists that can take files count. */
export function listAt(x: number, y: number, from: string | null) {
  const el = document.elementFromPoint(x, y);
  const list = el?.closest<HTMLElement>("[data-list]");
  if (!el || !list || list.dataset.list === from) return null;
  const tab = get().tabs.find((t) => t.id === list.dataset.list);
  // What comes from the Finder or File Explorer is on this computer already.
  if (tab?.state !== "connected" || !tab.path || (!from && !tab.hostId)) return null;
  return { tabId: tab.id, folder: el.closest<HTMLElement>("[data-folder]")?.dataset.folder ?? null };
}

/** Looks again at what is under the pointer, after the lists have changed there. */
export function lookAgain() {
  const { carrying: c } = get();
  if (c) set({ over: listAt(c.x, c.y, c.from) });
}

const FAR_ENOUGH = 5;

/**
 * Follows the pointer from a file to where it is let go. The browser's own drag and drop is not
 * available for this, because the window uses it for files from the Finder or File Explorer.
 */
export function carry(e: PointerEvent, from: Tab, names: () => string[], done: (to: Tab, folder: string | null) => void) {
  if (e.button !== 0) return;
  const start = { x: e.clientX, y: e.clientY };
  let carried: string[] | null = null;
  const move = (ev: globalThis.PointerEvent) => {
    if (!carried) {
      if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < FAR_ENOUGH) return;
      carried = names();
      if (!carried.length) return stop();
    }
    ev.preventDefault();
    set({ carrying: { from: from.id, names: carried, x: ev.clientX, y: ev.clientY }, over: listAt(ev.clientX, ev.clientY, from.id) });
  };
  const stop = () => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", drop);
    removeEventListener("pointercancel", stop);
    removeEventListener("blur", stop);
    removeEventListener("keydown", key, true);
    if (get().carrying) set({ carrying: null, over: null });
  };
  const drop = (ev: globalThis.PointerEvent) => {
    const over = listAt(ev.clientX, ev.clientY, from.id);
    const { tabs } = get();
    const was = !!carried;
    stop();
    if (!was) return;
    // Letting go is not a click on whatever is there.
    const quiet = (c: MouseEvent) => c.stopPropagation();
    addEventListener("click", quiet, { capture: true, once: true });
    setTimeout(() => removeEventListener("click", quiet, true));
    const to = tabs.find((t) => t.id === over?.tabId);
    if (to) done(to, over!.folder);
  };
  const key = (k: KeyboardEvent) => {
    if (k.key !== "Escape" || !carried) return;
    k.preventDefault();
    k.stopPropagation();
    stop();
  };
  addEventListener("pointermove", move);
  addEventListener("pointerup", drop);
  addEventListener("pointercancel", stop);
  addEventListener("blur", stop);
  addEventListener("keydown", key, true);
}
