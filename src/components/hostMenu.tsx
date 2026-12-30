import { ipc } from "../lib/ipc";
import { hostsUsing } from "../lib/hosts";
import { attempt, get, refresh, set, toast } from "../lib/store";
import type { Host, Key } from "../lib/types";
import { connectHost, openFor } from "../terminal/sessions";
import { Jack } from "./Jack";
import { ask } from "./Overlays";
import type { MenuItem } from "./ui";

export async function patchHost(id: string, change: Record<string, unknown>) {
  if ((await attempt(ipc.call("patch_host", { id, ...change }))).ok) await refresh();
}

/** Plugs a key into a host, with a way back. */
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
        label: k.name, mark: <Jack cord={k.cord} state="plug" size={16} />, checked: p.auth === "key" && p.keyId === k.id, run: () => void assignKey(host, k, profileId),
      })),
    "line",
    { label: "Change sign-in method\u2026", icon: "edit", run: () => set({ sheet: { host, profileId } }) },
  ];
}

/** A key was dropped on a host. Is it on the server already, or does it still have to go there? */
export const dropMenu = (host: Host, key: Key): MenuItem[] => [
  { heading: `${key.name} for ${host.name}` },
  { label: "Use it", note: "Already on the server", icon: "check", run: () => void assignKey(host, key) },
  { label: "Put it on the server, then use it", icon: "upload", run: () => set({ installing: { hostId: host.id, profileId: host.defaultProfileId, keyId: key.id } }) },
];

/** The hosts a key can be plugged into, for people who would rather not drag. */
export function plugMenu(key: Key): MenuItem[] {
  const used = new Set(hostsUsing(key.id, get().snap!.hosts).map((x) => x.host.id));
  const hosts = get().snap!.hosts;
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
        <p>This removes the host, its {h.profiles.length > 1 ? `${h.profiles.length} profiles` : "profile"}, notes and any saved password from Patchbay.</p>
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
      items.push({ label: p.name, note: p.id === h.defaultProfileId ? "Default" : undefined, icon: "terminal", run: () => void connectHost(h.id, { profileId: p.id }) });
    }
    items.push("line");
  }
  items.push({ label: "New session here", icon: "terminal", run: () => void connectHost(h.id, { app: "builtin", another: true }) });
  items.push(
    { label: "Files", icon: "folder", run: () => openFor(h.id, "files") },
    { label: "Server status", icon: "gauge", run: () => openFor(h.id, "server") },
    { label: "Run a command\u2026", icon: "commands", run: () => set({ runSheet: { name: "", command: "", hostIds: [h.id] } }) },
    { label: "New port\u2026", icon: "ports", run: () => set({ portSheet: { hostId: h.id } }) },
    "line",
  );
  for (const t of terminals.filter((t) => t.id !== settings.openIn)) {
    items.push({ label: `Open in ${t.name}`, icon: "external", run: () => void connectHost(h.id, { app: t.id }) });
  }
  if (others.length) {
    items.push({
      label: "Connect with another key\u2026",
      icon: "key",
      run: () => set({ palette: false, pickKeyFor: h.id }),
    });
    items.push({ label: "Put a key on this server\u2026", icon: "upload", run: () => set({ installing: { hostId: h.id, profileId: h.defaultProfileId, keyId: "" } }) });
  }
  items.push("line", { label: "Edit\u2026", icon: "edit", run: () => set({ sheet: { host: h } }) });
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
  if (workspaces.length) {
    items.push("line", { heading: "Workspace" });
    for (const w of workspaces) items.push({ label: w.name, checked: h.workspaceId === w.id, icon: "folder", run: () => void patchHost(h.id, { workspaceId: h.workspaceId === w.id ? null : w.id }) });
  }
  items.push("line", { label: "Delete\u2026", icon: "trash", danger: true, run: () => deleteHost(h) });
  return items;
}
