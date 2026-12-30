import { type KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Button, Dialog, IconButton, Menu, type MenuAt, MenuButton, type MenuItem, cx } from "../components/ui";
import { list as sentence, plural, stamp } from "../lib/format";
import { asError, ipc } from "../lib/ipc";
import { panes } from "../lib/layout";
import { REVEAL, isMac } from "../lib/platform";
import { type Tab, attempt, get, set, toast, useStore } from "../lib/store";
import { quote, size } from "../lib/text";
import type { AppError, FileEntry, Listing, Transfer } from "../lib/types";
import { isTerminal, link, session, showTab } from "../terminal/sessions";

type Sort = "name" | "size" | "modified";
const join = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);
const parent = (p: string) => p.replace(/\/[^/]*$/, "") || "/";
const NONE: Transfer[] = [];

/** The files of a server, through the connection its terminal is using. */
export function Files({ tab, on, mine }: { tab: Tab; on: boolean; mine: boolean }) {
  const [at, setAt] = useState<Listing | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [loading, setLoading] = useState(false);
  const [hidden, setHidden] = useState(false);
  const [sort, setSort] = useState<{ by: Sort; down: boolean }>({ by: "name", down: false });
  const [filter, setFilter] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [cursor, setCursor] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<string | null>(null);
  /** The entry being renamed, or "" for a new folder. */
  const [naming, setNaming] = useState<string | null>(null);
  const [typing, setTyping] = useState(false);
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const [clash, setClash] = useState<{ token: string; conflicts: string[] } | null>(null);
  const transfers = useStore((s) => s.transfers[tab.id] ?? NONE);
  const dragging = useStore((s) => s.dragging) && on && tab.state === "connected";
  const box = useRef<HTMLUListElement>(null);
  const l = useMemo(() => link(tab.id), [tab.id]);
  const connected = tab.state === "connected";
  const path = at?.path;

  useEffect(() => {
    if (on) l.wake();
  }, [on, l]);

  const load = useCallback(
    async (to?: string, select?: string) => {
      setLoading(true);
      try {
        const next = await ipc.call<Listing>("files_list", { id: l.live, path: to });
        setAt((old) => {
          if (old?.path !== next.path) {
            setFilter(null);
            box.current?.scrollTo(0, 0);
          }
          return next;
        });
        setError(null);
        setNaming(null);
        // After leaving a folder, that folder is the one selected, so going back in is one key.
        setPicked((old) => new Set(select ? [select] : next.entries.map((e) => e.name).filter((n) => old.has(n) && next.path === to)));
        setCursor(select ?? null);
        setAnchor(select ?? null);
      } catch (e) {
        setError(asError(e));
      }
      setLoading(false);
    },
    [l],
  );

  // On connecting, and after a dropped connection, look where the user was.
  const where = useRef<string>(undefined);
  where.current = path;
  useEffect(() => {
    if (connected) void load(where.current);
  }, [connected, load]);

  // New files should be there without asking.
  const arrived = transfers.filter((t) => t.upload && t.state !== "running" && t.state !== "counting").length;
  useEffect(() => {
    if (arrived && where.current) void load(where.current);
  }, [arrived, load]);

  const upload = useCallback(
    async (a: { token?: string; folders?: boolean; onConflict?: "replace" | "keepBoth" }) => {
      const r = await attempt(ipc.call<null | { token: string; conflicts: string[] } | { transfer: string }>("files_upload", { id: l.live, dir: where.current, onConflict: "ask", ...a }));
      if (r.ok && r.value && "conflicts" in r.value) setClash(r.value);
    },
    [l],
  );

  useEffect(() => {
    const drop = (e: Event) => {
      const d = (e as CustomEvent<{ tabId: string; token: string }>).detail;
      if (d.tabId === tab.id) void upload({ token: d.token });
    };
    addEventListener("patchbay:upload", drop);
    return () => removeEventListener("patchbay:upload", drop);
  }, [tab.id, upload]);

  useEffect(() => {
    if (!on || !mine) return;
    const find = () => setFilter((f) => f ?? "");
    addEventListener("patchbay:find", find);
    return () => removeEventListener("patchbay:find", find);
  }, [on, mine]);

  const shown = useMemo(() => {
    const words = filter?.toLowerCase() ?? "";
    const by = {
      name: (a: FileEntry, b: FileEntry) => a.name.localeCompare(b.name, undefined, { numeric: true }),
      size: (a: FileEntry, b: FileEntry) => a.size - b.size,
      modified: (a: FileEntry, b: FileEntry) => (a.modified ?? 0) - (b.modified ?? 0),
    }[sort.by];
    return (at?.entries ?? [])
      .filter((e) => (hidden || !e.name.startsWith(".")) && e.name.toLowerCase().includes(words))
      .sort((a, b) => Number(b.kind === "folder") - Number(a.kind === "folder") || (sort.down ? -1 : 1) * by(a, b) || a.name.localeCompare(b.name));
  }, [at, hidden, filter, sort]);
  const concealed = (at?.entries.length ?? 0) - (at?.entries.filter((e) => !e.name.startsWith(".")).length ?? 0);

  const terminal = useStore((s) => {
    const g = s.groups.find((x) => x.id === tab.group);
    return g && panes(g.layout).map((id) => s.tabs.find((t) => t.id === id)).find((t) => t && isTerminal(t) && t.hostId === tab.hostId && t.state === "connected");
  });

  const paths = () => shown.filter((e) => picked.has(e.name) && !e.odd).map((e) => join(path!, e.name));
  const pick = (name: string, how: { add?: boolean; range?: boolean } = {}) => {
    const names = shown.map((e) => e.name);
    if (how.range && anchor && names.includes(anchor)) {
      const [i, j] = [names.indexOf(anchor), names.indexOf(name)].sort((a, b) => a - b);
      setPicked(new Set(names.slice(i, j + 1)));
    } else {
      setPicked((old) => {
        if (!how.add) return new Set([name]);
        const next = new Set(old);
        if (!next.delete(name)) next.add(name);
        return next;
      });
      setAnchor(name);
    }
    setCursor(name);
  };
  const open = (e: FileEntry) => {
    if (e.odd) return toast("The name of this one is not valid text, so it cannot be opened from here.", { tone: "error" });
    if (e.kind === "folder") return void load(join(path!, e.name));
    void attempt(ipc.call("files_edit", { id: l.live, path: join(path!, e.name) })).then((r) => r.ok && toast(`Opened ${e.name}. Each time you save it, it goes back to the server.`));
  };
  const up = () => path && path !== "/" && void load(parent(path), path.split("/").at(-1));
  const download = async (choose: boolean) => {
    const p = paths();
    if (p.length) await attempt(ipc.call("files_download", { id: l.live, paths: p, choose }));
  };
  const remove = () => {
    const p = paths();
    const names = p.map((x) => x.split("/").at(-1)!);
    if (!p.length) return;
    ask({
      title: names.length === 1 ? `Delete ${names[0]}?` : `Delete ${names.length} items?`,
      body: <p>{names.length > 1 && names.length < 6 && `${sentence(names)}. `}They are deleted from the server at once. There is no Bin to bring them back from.</p>,
      action: "Delete",
      danger: true,
      run: async () => {
        await attempt(ipc.call("files_delete", { id: l.live, paths: p }));
        await load(path);
      },
    });
  };
  const rename = async (name: string) => {
    const from = naming!;
    if (!name.trim() || name === from) return setNaming(null);
    const r = await attempt(from ? ipc.call("files_rename", { id: l.live, dir: path, from, name }) : ipc.call("files_make_folder", { id: l.live, dir: path, name }));
    if (r.ok) await load(path, name.trim());
    box.current?.focus();
  };

  const items = (): MenuItem[] => {
    const one = picked.size === 1 ? shown.find((e) => picked.has(e.name)) : undefined;
    if (!picked.size) return newItems;
    return [
      ...(one ? [{ label: one.kind === "folder" ? "Open" : "Edit", icon: one.kind === "folder" ? "folder" : "edit", disabled: one.odd || one.kind === "other", run: () => open(one) } as MenuItem] : []),
      { label: "Download", icon: "download", run: () => void download(false) },
      { label: "Download to\u2026", run: () => void download(true) },
      "line",
      ...(one ? [{ label: "Rename\u2026", disabled: one.odd, run: () => setNaming(one.name) } as MenuItem] : []),
      { label: picked.size > 1 ? "Copy paths" : "Copy path", icon: "copy", run: () => void attempt(ipc.call("copy_text", { text: paths().join("\n") })) },
      ...(terminal && one?.kind === "folder" ? [{ label: "Go there in the terminal", icon: "terminal", run: () => { showTab(terminal.id); session(terminal.id).insert(`cd ${quote(join(path!, one.name))}`); } } as MenuItem] : []),
      "line",
      { label: "Delete\u2026", icon: "trash", danger: true, run: remove },
    ];
  };
  const newItems: MenuItem[] = [
    { label: "Upload files\u2026", icon: "upload", run: () => void upload({}) },
    { label: "Upload folders\u2026", icon: "folder", run: () => void upload({ folders: true }) },
    "line",
    { label: "New folder", icon: "folderPlus", run: () => setNaming("") },
  ];

  const keys = (e: KeyboardEvent) => {
    if (e.target !== box.current) return;
    const names = shown.map((x) => x.name);
    const i = cursor ? names.indexOf(cursor) : -1;
    const go = (n: number) => {
      const name = names[Math.max(0, Math.min(names.length - 1, n))];
      if (!name) return;
      pick(name, { range: e.shiftKey });
      document.getElementById(`${tab.id}-${name}`)?.scrollIntoView({ block: "nearest" });
    };
    const one = shown[i];
    // As in the Finder, or in File Explorer.
    const held = isMac ? e.metaKey : e.ctrlKey;
    if (e.key === "ArrowUp" && (isMac ? e.metaKey : e.altKey)) up();
    else if (e.key === "ArrowDown" && isMac && e.metaKey) one && open(one);
    else if (e.key === "ArrowDown") go(i + 1);
    else if (e.key === "ArrowUp") go(i < 0 ? names.length - 1 : i - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(names.length - 1);
    else if (e.key === "Enter") one && open(one);
    else if (e.key === "F2") one && !one.odd && setNaming(one.name);
    else if (e.key === "Backspace" && isMac && e.metaKey) remove();
    else if (e.key === "Backspace") up();
    else if (e.key === "Delete") remove();
    else if (e.key === "Escape") setPicked(new Set());
    else if (e.key === "a" && held) setPicked(new Set(names));
    else if (e.key.length === 1 && !e.metaKey && !e.ctrlKey && e.key !== " ") {
      const after = [...names.slice(i + 1), ...names.slice(0, i + 1)];
      const hit = after.find((n) => n.toLowerCase().startsWith(e.key.toLowerCase()));
      if (hit) go(names.indexOf(hit));
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  const crumbs = path === "/" ? [] : (path?.slice(1).split("/") ?? []);
  const head = (by: Sort, label: string) => (
    <button type="button" className={cx(sort.by === by && "on")} aria-label={`Sort by ${label.toLowerCase()}`} onClick={() => setSort({ by, down: sort.by === by ? !sort.down : by !== "name" })}>
      {label}
      {sort.by === by && <span className={cx("sort", sort.down && "sort-down")}><Icon name="down" size={11} /></span>}
    </button>
  );
  return (
    <div className="files">
      <div className="files-bar">
        <IconButton icon="up" label="Up one folder" disabled={!connected || !path || path === "/"} onClick={up} />
        {typing ? (
          <input
            className="input mono"
            autoFocus
            aria-label="Folder on the server"
            defaultValue={path}
            spellCheck={false}
            onFocus={(e) => e.target.select()}
            onBlur={() => setTyping(false)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setTyping(false);
              if (e.key === "Enter") {
                void load(e.currentTarget.value.trim());
                setTyping(false);
              }
            }}
          />
        ) : (
          <nav className="crumbs" aria-label="Folder">
            <button type="button" onClick={() => void load("/")} disabled={!connected}>/</button>
            {crumbs.map((c, i) => (
              <button key={i} type="button" disabled={!connected} title={i === crumbs.length - 1 ? "Type a path" : undefined} onClick={() => (i === crumbs.length - 1 ? setTyping(true) : void load(`/${crumbs.slice(0, i + 1).join("/")}`))}>
                {c}
              </button>
            ))}
          </nav>
        )}
        <IconButton icon="home" label="Home folder" disabled={!connected} onClick={() => void load()} />
        <IconButton icon={hidden ? "eye" : "eyeOff"} label={hidden ? "Hide hidden files" : `Show ${plural(concealed, "hidden file")}`} aria-pressed={hidden} disabled={!connected} onClick={() => setHidden(!hidden)} />
        <IconButton icon="reload" label="Look again" disabled={!connected || loading} onClick={() => void load(path)} />
        <MenuButton className="icon-btn" label="Upload or make a folder" right disabled={!connected} items={() => newItems}><Icon name="plus" /></MenuButton>
      </div>
      {filter !== null && (
        <div className="files-filter">
          <Icon name="search" size={14} />
          <input
            autoFocus
            aria-label="Filter this folder"
            placeholder="Filter this folder"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setFilter(null);
              if (e.key === "ArrowDown" || e.key === "Enter") box.current?.focus();
            }}
          />
          <small>{shown.length} of {at?.entries.length ?? 0}</small>
          <IconButton icon="close" size={13} label="Close the filter" onClick={() => setFilter(null)} />
        </div>
      )}
      {error && (
        <div className="files-error" role="alert">
          <Icon name="alert" />
          <span className="grow">{error.message}{error.hint && <small>{error.hint}</small>}</span>
          <Button small onClick={() => setError(null)}>Dismiss</Button>
        </div>
      )}
      <div className="files-head">{head("name", "Name")}{head("size", "Size")}{head("modified", "Changed")}</div>
      <ul
        ref={box}
        className="files-list"
        role="listbox"
        aria-multiselectable
        aria-label={path ? `Files in ${path}` : "Files"}
        aria-activedescendant={cursor ? `${tab.id}-${cursor}` : undefined}
        aria-busy={loading}
        tabIndex={0}
        onKeyDown={keys}
        onClick={(e) => e.target === box.current && setPicked(new Set())}
        onContextMenu={(e) => {
          e.preventDefault();
          if (e.target === box.current) setPicked(new Set());
          if (connected) setMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        {naming === "" && <li className="file"><Icon name="folder" /><NameInput value="" label="New folder name" onDone={rename} /></li>}
        {shown.map((e) => (
          <li
            key={e.name}
            id={`${tab.id}-${e.name}`}
            role="option"
            aria-selected={picked.has(e.name)}
            className={cx("file", `file-${e.kind}`, picked.has(e.name) && "on", cursor === e.name && "at")}
            title={`${e.mode}${e.link ? ", a link" : ""}`}
            onClick={(ev) => pick(e.name, { add: ev.metaKey || ev.ctrlKey, range: ev.shiftKey })}
            onDoubleClick={() => open(e)}
            onContextMenu={() => !picked.has(e.name) && pick(e.name)}
          >
            <Icon name={e.kind === "folder" ? "folder" : "file"} />
            {naming === e.name ? <NameInput value={e.name} label={`New name for ${e.name}`} onDone={rename} /> : <span className="file-name">{e.name}{e.link && <Icon name="external" size={11} />}</span>}
            <span>{e.kind === "file" ? size(e.size) : ""}</span>
            <span>{stamp(e.modified && e.modified * 1000)}</span>
          </li>
        ))}
        {at && !shown.length && naming !== "" && (
          <li className="files-none">{filter ? "Nothing here matches." : at.entries.length ? "Only hidden files here." : "This folder is empty. Drop files here to upload them."}</li>
        )}
        {at?.cut && <li className="files-none">There are more files than can be shown. Use the terminal to see the rest.</li>}
      </ul>
      {picked.size > 0 && (
        <div className="files-picked">
          <span className="grow">{plural(picked.size, "item")} selected</span>
          <Button small icon="download" onClick={() => void download(false)}>Download</Button>
          <MenuButton className="icon-btn" label="More for the selected items" right items={items} />
        </div>
      )}
      {transfers.length > 0 && <Transfers tab={tab} list={transfers} />}
      {dragging && <div className="files-drop"><p>Drop to upload to <strong>{crumbs.at(-1) ?? "/"}</strong></p></div>}
      {menu && <Menu at={menu} label="Files" items={items()} onClose={() => setMenu(null)} />}
      {clash && (
        <Dialog
          title={clash.conflicts.length === 1 ? `${clash.conflicts[0]} is already there` : `${clash.conflicts.length} of these are already there`}
          onClose={() => setClash(null)}
          footer={
            <>
              <Button onClick={() => setClash(null)}>Cancel</Button>
              <span className="grow" />
              <Button tone="danger" onClick={() => { setClash(null); void upload({ token: clash.token, onConflict: "replace" }); }}>Replace</Button>
              <Button tone="primary" onClick={() => { setClash(null); void upload({ token: clash.token, onConflict: "keepBoth" }); }}>Keep both</Button>
            </>
          }
        >
          <div className="prose">
            {clash.conflicts.length > 1 && <p>{sentence(clash.conflicts.slice(0, 6))}{clash.conflicts.length > 6 && ` and ${clash.conflicts.length - 6} more`}.</p>}
            <p>{clash.conflicts.length > 1 ? "Keep both adds a number to the new names." : "Keep both adds a number to the new name."} Replacing cannot be undone. In a folder, only files with the same name are replaced.</p>
          </div>
        </Dialog>
      )}
    </div>
  );
}

function NameInput({ value, label, onDone }: { value: string; label: string; onDone: (name: string) => void }) {
  const [name, setName] = useState(value);
  const done = useRef(false);
  const end = (n: string) => {
    if (done.current) return;
    done.current = true;
    onDone(n);
  };
  return (
    <input
      className="input"
      autoFocus
      aria-label={label}
      value={name}
      spellCheck={false}
      onChange={(e) => setName(e.target.value)}
      // Select the name without its extension, as the Finder does.
      onFocus={(e) => e.target.setSelectionRange(0, value.lastIndexOf(".") > 0 ? value.lastIndexOf(".") : value.length)}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onBlur={() => end(name)}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") end(name);
        if (e.key === "Escape") end("");
      }}
    />
  );
}

function Transfers({ tab, list }: { tab: Tab; list: Transfer[] }) {
  const busy = (t: Transfer) => t.state === "running" || t.state === "counting";
  const keep = (f: (t: Transfer) => boolean) => set((s) => ({ transfers: { ...s.transfers, [tab.id]: (s.transfers[tab.id] ?? []).filter(f) } }));
  const id = () => link(tab.id).live;
  return (
    <section className="transfers" aria-label="Copies">
      <ul>
        {list.map((t) => (
          <li key={t.id} className={cx(t.state === "failed" && "bad")}>
            <Icon name={t.upload ? "upload" : "download"} size={14} />
            <span className="grow">
              <strong>{t.name}</strong>
              <small role={busy(t) ? undefined : "status"}>
                {t.state === "counting" && "Looking through the files"}
                {t.state === "running" && `${size(t.done)} of ${size(t.total)}${t.files > 1 ? `, ${plural(t.files, "file")}` : ""}`}
                {t.state === "done" && [t.note ?? (t.upload ? "Uploaded" : "In your Downloads folder"), t.note ? "" : size(t.total)].filter(Boolean).join(", ")}
                {t.state === "failed" && t.note}
                {t.state === "cancelled" && "Stopped"}
              </small>
            </span>
            {t.state === "done" && !t.upload && <Button small tone="ghost" onClick={() => void attempt(ipc.call("files_reveal", { id: id(), transfer: t.id }))}>{REVEAL}</Button>}
            {busy(t) ? (
              <IconButton icon="close" size={13} label={`Stop copying ${t.name}`} onClick={() => void attempt(ipc.call("files_cancel", { id: id(), transfer: t.id }))} />
            ) : (
              <IconButton icon="close" size={13} label={`Clear ${t.name}`} onClick={() => keep((x) => x.id !== t.id)} />
            )}
            {busy(t) && <progress max={t.total || 1} value={t.state === "counting" ? undefined : t.done} aria-label={`Copying ${t.name}`} />}
          </li>
        ))}
      </ul>
      {list.filter((t) => !busy(t)).length > 1 && <button type="button" className="link" onClick={() => keep(busy)}>Clear finished</button>}
    </section>
  );
}

/** Where files let go over the window should be sent, if a file browser is showing. */
export function dropTarget(): Tab | undefined {
  const { view, tabs, activeTab, groups } = get();
  if (view !== "sessions") return;
  const mine = tabs.find((t) => t.id === activeTab);
  const g = groups.find((x) => x.id === mine?.group);
  const here = g ? panes(g.layout).map((id) => tabs.find((t) => t.id === id)!) : [];
  return [mine, ...here].find((t) => t?.pane.kind === "files" && t.state === "connected");
}
