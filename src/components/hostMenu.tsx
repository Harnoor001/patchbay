import { ipc } from "../lib/ipc";
import { openAccess } from "../lib/access";
import { defaultProfile, hostsUsing, isFtp, speaksSsh } from "../lib/hosts";
import { attempt, get, refresh, set, toast } from "../lib/store";
import type { Host, Key } from "../lib/types";
import { connectHost, openDatabase, openFiles, openStatus } from "../terminal/sessions";
import { Cursor } from "./Cursor";
import { ask } from "./Overlays";
import type { MenuItem } from "./ui";

export async function patchHost(id: string, change: Record<string, unknown>) {
  if ((await attempt(ipc.call("patch_host", { id, ...change }))).ok) await refresh();
}

/** Gives a host another key, with a way back. */
export async function assignKey(host: Host, key: Key, profileId = host.defaultProfileId) {
  const p = host.profiles.find((x) => x.id === profileId);
  if (!p || (p.auth === "key" && p.keyId === key.id)) return;
  if (!(await attempt(ipc.call("set_host_key", { hostId: host.id, profileId, keyId: key.id }))).ok) return;
  await refresh();
  toast(`${host.name} now uses ${key.name}.`, {
    action: {
      label: "Undo",
      run: async () => {
        if ((await attempt(ipc.call("restore_host", { host }))).ok) await refresh();
      },
    },
  });
}

export function keyMenu(host: Host, profileId = host.defaultProfileId): MenuItem[] {
  const p = host.profiles.find((x) => x.id === profileId)!;
  return [
    { heading: "Sign in with" },
    ...get()
      .snap!.keys.filter((k) => !k.hidden)
      .map((k): MenuItem => ({
        label: k.name, mark: <Cursor cord={k.cord} state="live" />, checked: p.auth === "key" && p.keyId === k.id, run: () => void assignKey(host, k, profileId),
      })),
    "line",
    { label: "Change sign-in method\u2026", icon: "edit", run: () => set({ sheet: { host, profileId } }) },
  ];
}

/** The hosts a key can be given to. */
export function plugMenu(key: Key): MenuItem[] {
  const used = new Set(hostsUsing(key.id, get().snap!.hosts).map((x) => x.host.id));
  const hosts = get().snap!.hosts.filter(speaksSsh);
  if (!hosts.length) return [{ heading: "No hosts yet" }];
  return [
    { heading: `Use ${key.name} for` },
    ...hosts.map((h): MenuItem => ({ label: h.name, checked: used.has(h.id), run: () => void assignKey(h, key) })),
  ];
}

export function deleteHost(h: Host) {
  ask({
    title: `Delete ${h.name}?`,
    body: (
      <>
        <p>This removes the host, its {h.profiles.length > 1 ? `${h.profiles.length} profiles` : "profile"}, notes, databases and saved passwords from Patchbay.</p>
        <p>The server itself, your key files and ~/.ssh/config are not changed.</p>
      </>
    ),
    action: "Delete host",
    danger: true,
    run: async () => {
      if ((await attempt(ipc.call("delete_host", { id: h.id }))).ok) {
        await refresh();
        toast(`Deleted ${h.name}.`);
      }
    },
  });
}

export function hostMenu(h: Host): MenuItem[] {
  const { snap } = get();
  const { terminals, keys, workspaces, settings } = snap!;
  const others = keys.filter((k) => !k.hidden && k.hasPrivate);
  const items: MenuItem[] = [];
  if (h.profiles.length > 1) {
    items.push({ heading: "Connect with profile" });
    for (const p of h.profiles) {
      items.push({ label: p.name, note: p.id === h.defaultProfileId ? "Default" : undefined, icon: isFtp(p) ? "folder" : "terminal", run: () => void connectHost(h.id, { profileId: p.id }) });
    }
    items.push("line");
  }
  const ssh = speaksSsh(h);
  if (isFtp(defaultProfile(h))) items.push({ label: "Files", icon: "folder", run: () => openFiles(h.id) });
  // Only one program at a time can use a serial port.
  else if (defaultProfile(h).protocol !== "serial") items.push({ label: "New session here", icon: "terminal", run: () => void connectHost(h.id, { app: "builtin", another: true }) });
  if (ssh) items.push(
    { label: "Files", icon: "folder", run: () => openFiles(h.id) },
    { label: "Server status", icon: "gauge", run: () => openStatus(h.id) },
    { label: "Run a command\u2026", icon: "commands", run: () => set({ runSheet: { name: "", command: "", hostIds: [h.id] } }) },
    { label: "New port\u2026", icon: "ports", run: () => set({ portSheet: { hostId: h.id } }) },
    "line",
    ...snap!.databases.filter((d) => d.hostId === h.id).map((d): MenuItem => ({ label: `Open ${d.name}`, icon: "database", run: () => openDatabase(d.id) })),
    { label: "New database\u2026", icon: "database", run: () => set({ databaseSheet: { hostId: h.id } }) },
    "line",
  );
  for (const t of ssh ? terminals.filter((t) => t.id !== settings.openIn) : []) {
    items.push({ label: `Open in ${t.name}`, icon: "external", run: () => void connectHost(h.id, { app: t.id }) });
  }
  if (ssh && others.length) {
    items.push({
      label: "Connect with another key\u2026",
      icon: "key",
      run: () => set({ palette: false, pickKeyFor: h.id }),
    });
    items.push({ label: "Put a key on this server\u2026", icon: "upload", run: () => set({ installing: { hostId: h.id, profileId: h.defaultProfileId, keyId: "" } }) });
  }
  if (ssh) items.push({ label: "Who can get in", icon: "lock", run: () => openAccess(h) });
  if (items.length && items.at(-1) !== "line") items.push("line");
  items.push({ label: "Edit\u2026", icon: "edit", run: () => set({ sheet: { host: h } }) });
  items.push({
    label: "Duplicate",
    icon: "duplicate",
    run: async () => {
      const r = await attempt(ipc.call<Host>("duplicate_host", { id: h.id }));
      if (r.ok) {
        await refresh();
        toast(`Added ${r.value.name}.`, { action: { label: "Edit", run: () => set({ sheet: { host: get().snap!.hosts.find((x) => x.id === r.value.id)! } }) } });
      }
    },
  });
  items.push({ label: h.pinned ? "Unpin" : "Pin to the top", icon: h.pinned ? "unpin" : "pin", run: () => void patchHost(h.id, { pinned: !h.pinned }) });
  items.push("line", { heading: "Workspace" });
  for (const w of workspaces) items.push({ label: w.name, checked: h.workspaceId === w.id, icon: "folder", run: () => void patchHost(h.id, { workspaceId: h.workspaceId === w.id ? null : w.id }) });
  items.push({ label: "New workspace\u2026", icon: "folderPlus", run: () => set({ naming: { hostId: h.id } }) });
  items.push("line", { label: "Delete\u2026", icon: "trash", danger: true, run: () => deleteHost(h) });
  return items;
}
