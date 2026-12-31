import { type KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../components/Icon";
import { ask } from "../components/Overlays";
import { Button, IconButton, Menu, type MenuAt, MenuButton, type MenuItem, cx } from "../components/ui";
import { across, baseName, carry, copyAcross, inPlace, isBusy, lookAgain, placeName, upload, within } from "../lib/copies";
import { duration, list as sentence, plural, stamp } from "../lib/format";
import { isSsh } from "../lib/hosts";
import { asError, ipc } from "../lib/ipc";
import { panes } from "../lib/layout";
import { BIN, COMPUTER, REVEAL, isMac, isWindows, keyHint, pathHere } from "../lib/platform";
import { type Tab, attempt, get, set, toast, useStore } from "../lib/store";
import { quote, size } from "../lib/text";
import type { AppError, FileEntry, Listing, Transfer } from "../lib/types";
import { isTerminal, link, openFiles, profileOf, seeAs, session, showTab, sideOf } from "../terminal/sessions";

type Sort = "name" | "size" | "modified";
const parent = (p: string) => p.replace(/\/[^/]*$/, "") || "/";
/** How long a dragged file rests on a folder before the folder opens. */
const REST = 900;
const NONE: Transfer[] = [];

const note = (id: string, change: Partial<Tab>) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...change } : t)) }));

/** The files of a server, or of this computer. */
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
  const transfers = useStore((s) => s.transfers[tab.id] ?? NONE);
  const other = useStore((s) => across(tab, s));
  const over = useStore((s) => (s.over?.tabId === tab.id ? s.over : null));
  const snap = useStore((s) => s.snap);
  const box = useRef<HTMLUListElement>(null);
  const l = useMemo(() => link(tab.id), [tab.id]);
  const connected = tab.state === "connected";
  const path = at?.path;
  const here = !tab.hostId;
  const side = sideOf(tab);
  /** Where a click on "Copy" would put things. */
  const target = other?.state === "connected" && other.path ? { tab: other, name: inPlace(placeName(other, snap)), dir: other.path } : null;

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
        note(tab.id, { path: next.path });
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
    [l, tab.id],
  );

  // On connecting, and after a dropped connection, look where the user was.
  const where = useRef<string>(undefined);
  where.current = path ?? tab.path;
  useEffect(() => {
    if (connected) void load(where.current);
  }, [connected, load]);

  // New files should be there without asking, whichever list started the copy.
  const arrived = useStore((s) => {
    const place = here ? "" : placeName(tab, s.snap);
    return Object.values(s.transfers).flat().filter((t) => !isBusy(t) && t.to === place && !!path && (t.dir === path || t.dir.startsWith(within(path, "")))).length;
  });
  useEffect(() => {
    if (arrived && where.current) void load(where.current);
  }, [arrived, load]);

  // Other programs change this computer's folders all the time.
  useEffect(() => {
    if (!here || !on || !connected) return;
    const look = () => where.current && void load(where.current);
    addEventListener("focus", look);
    return () => removeEventListener("focus", look);
  }, [here, on, connected, load]);

  // While something is dragged over this list: folders open after a moment, and the edges scroll.
  const into = over?.folder;
  useEffect(() => {
    if (into == null || !path) return;
    const t = setTimeout(() => void load(within(path, into)).then(() => requestAnimationFrame(lookAgain)), REST);
    return () => clearTimeout(t);
  }, [into, path, load]);
  const hovering = !!over;
  useEffect(() => {
    if (!hovering) return;
    const t = setInterval(() => {
      const r = box.current?.getBoundingClientRect();
      const y = get().carrying?.y;
      if (!r || y === undefined) return;
      const by = y < r.top + 34 ? -9 : y > r.bottom - 34 ? 9 : 0;
      if (!by) return;
      box.current!.scrollTop += by;
      lookAgain();
    }, 16);
    return () => clearInterval(t);
  }, [hovering]);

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
      .filter((e) => (hidden || !e.hidden) && e.name.toLowerCase().includes(words))
      .sort((a, b) => Number(b.kind === "folder") - Number(a.kind === "folder") || (sort.down ? -1 : 1) * by(a, b) || a.name.localeCompare(b.name));
  }, [at, hidden, filter, sort]);
  const concealed = at?.entries.filter((e) => e.hidden).length ?? 0;

  const terminal = useStore((s) => {
    const g = s.groups.find((x) => x.id === tab.group);
    return g && panes(g.layout).map((id) => s.tabs.find((t) => t.id === id)).find((t) => t && isTerminal(t) && t.hostId === tab.hostId && t.state === "connected");
  });

  /** A path as the user knows it. */
  const known = (p: string) => (here ? pathHere(p) : p);
  const paths = () => shown.filter((e) => picked.has(e.name) && !e.odd).map((e) => within(path!, e.name));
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
    const full = within(path!, e.name);
    if (e.kind === "folder") return void load(full);
    // Text opens in an editor. Whatever else is on this computer is one more click away.
    if (here) return void ipc.call("files_edit", { id: l.live, path: full }).catch(() => reveal(full));
    void attempt(ipc.call("files_edit", { id: l.live, path: full })).then((r) => r.ok && toast(`Opened ${e.name}. Each time you save it, it goes back to the server.`));
  };
  const reveal = (p: string) => void attempt(ipc.call("files_show", { id: l.live, path: p }));
  const send = (p = paths(), dir = target?.dir) => target && dir && void copyAcross(tab, p, target.tab, dir);
  const up = () => path && path !== "/" && void load(parent(path), path.split("/").at(-1));
  const download = async (choose: boolean) => {
    const p = paths();
    if (p.length) await attempt(ipc.call("files_download", { id: l.live, paths: p, choose }));
  };
  const remove = () => {
    const p = paths();
    const names = p.map((x) => x.split("/").at(-1)!);
    if (!p.length) return;
    if (here) {
      // They can be brought back, so there is nothing to ask.
      return void attempt(ipc.call("files_delete", { id: l.live, paths: p })).then((r) => {
        if (!r.ok) return;
        toast(names.length === 1 ? `Moved ${names[0]} to the ${BIN}.` : `Moved ${names.length} items to the ${BIN}.`);
        void load(path);
      });
    }
    ask({
      title: names.length === 1 ? `Delete ${names[0]}?` : `Delete ${names.length} items?`,
      body: <p>{names.length > 1 && names.length < 6 && `${sentence(names)}. `}They are deleted from the server at once. There is no {BIN} to bring them back from.</p>,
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
      ...(target ? [{ label: `Copy to ${target.name}`, icon: "copy", note: side ? keyHint(side === "left" ? "copy-right" : "copy-left") : undefined, run: () => send() } as MenuItem] : []),
      ...(here
        ? [{ label: REVEAL, icon: "external", disabled: picked.size !== 1, run: () => reveal(paths()[0]) } as MenuItem]
        : [{ label: "Download", icon: "download", run: () => void download(false) }, { label: "Download to\u2026", run: () => void download(true) }] as MenuItem[]),
      "line",
      ...(one ? [{ label: "Rename\u2026", disabled: one.odd, run: () => setNaming(one.name) } as MenuItem] : []),
      { label: picked.size > 1 ? "Copy paths" : "Copy path", run: () => void attempt(ipc.call("copy_text", { text: paths().map(known).join("\n") })) },
      ...(terminal && one?.kind === "folder" ? [{ label: "Go there in the terminal", icon: "terminal", run: () => { showTab(terminal.id); session(terminal.id).insert(`cd ${quote(within(path!, one.name))}`); } } as MenuItem] : []),
      "line",
      { label: here ? `Move to the ${BIN}` : "Delete\u2026", icon: "trash", danger: !here, run: remove },
    ];
  };
  const home = path && here ? get().snap?.sshDir.replace(/[\\/]\.ssh$/, "") : undefined;
  const newItems: MenuItem[] = [
    { label: "New folder", icon: "folderPlus", run: () => setNaming("") },
    ...(here
      ? ["line", { heading: "Go to" }, ...["Desktop", "Documents", "Downloads"].map((f): MenuItem => ({ label: f, icon: "folder", run: () => void load(isWindows ? f : `${home}/${f}`) })),
          { label: "Another folder\u2026", run: () => void attempt(ipc.call<string | null>("files_choose_folder")).then((r) => void (r.ok && r.value && load(r.value))) }] as MenuItem[]
      : ["line", { label: "Upload files\u2026", icon: "upload", run: () => void upload(tab, path!) }, { label: "Upload folders\u2026", icon: "folder", run: () => void upload(tab, path!, { folders: true }) }, "line",
          ...(side ? [] : [{ label: `Show beside this ${COMPUTER}`, icon: "laptop", run: () => openFiles(tab.hostId, { profileId: tab.profileId, path }) }]),
          ...(tab.pane.kind === "files" && tab.pane.as ? [{ label: "See as yourself again", icon: "hosts", run: () => seeAs(tab.id, null) }] : []),
          // Becoming another user takes a shell.
          ...(isSsh(profileOf(tab)) ? [{ label: "See as another user\u2026", icon: "key", run: () => set({ switching: tab.id }) }] : [])] as MenuItem[]),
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
    else if (held && side && e.key === (side === "left" ? "ArrowRight" : "ArrowLeft")) send();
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
    <div className={cx("files", over && over.folder === null && "files-over")} data-list={tab.id}>
      <div className="files-bar">
        <IconButton icon="up" label="Up one folder" disabled={!connected || !path || path === "/"} onClick={up} />
        {typing ? (
          <input
            className="input mono"
            autoFocus
            aria-label={here ? `Folder on this ${COMPUTER}` : "Folder on the server"}
            defaultValue={path === "/" ? path : known(path ?? "")}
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
            {path && <button type="button" className={cx(here && isWindows && "crumb-pc")} disabled={!connected} title={path === "/" ? "Type a path" : undefined} onClick={() => (path === "/" ? setTyping(true) : void load("/"))}>{here && isWindows ? "This PC" : "/"}</button>}
            {crumbs.map((c, i) => {
              // In a deep folder, the ones above the last three share one step.
              const above = crumbs.length - 4;
              if (i < above) return null;
              const last = i === crumbs.length - 1;
              const to = `/${crumbs.slice(0, i + 1).join("/")}`;
              const folded = above > 0 && i === above;
              return (
                <button key={to} type="button" disabled={!connected} title={last ? "Type a path" : folded ? known(to) : undefined} aria-label={folded ? `Up to ${c}` : undefined} onClick={() => (last ? setTyping(true) : void load(to))}>
                  {folded ? "\u2026" : c}
                </button>
              );
            })}
          </nav>
        )}
        <IconButton icon="home" label="Home folder" disabled={!connected} onClick={() => void load()} />
        <IconButton icon={hidden ? "eye" : "eyeOff"} label={hidden ? "Hide hidden files" : `Show ${plural(concealed, "hidden file")}`} aria-pressed={hidden} disabled={!connected} onClick={() => setHidden(!hidden)} />
        <IconButton icon="reload" label="Look again" disabled={!connected || loading} onClick={() => void load(path)} />
        <MenuButton className="icon-btn" label={here ? "New folder, or go somewhere" : "Upload, make a folder, and more"} right disabled={!connected} items={() => newItems}><Icon name="plus" /></MenuButton>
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
        aria-label={path ? `Files in ${known(path)}` : "Files"}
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
            className={cx("file", `file-${e.kind}`, picked.has(e.name) && "on", cursor === e.name && "at", over?.folder === e.name && "file-over")}
            data-folder={e.kind === "folder" && !e.odd ? e.name : undefined}
            onPointerDown={(ev) =>
              naming === null && connected &&
              carry(ev, tab, () => {
                if (picked.has(e.name)) return shown.filter((x) => picked.has(x.name) && !x.odd).map((x) => x.name);
                if (e.odd) return [];
                pick(e.name);
                return [e.name];
              }, (to, folder) => {
                const names = picked.has(e.name) ? shown.filter((x) => picked.has(x.name) && !x.odd).map((x) => x.name) : [e.name];
                const dir = get().tabs.find((t) => t.id === to.id)?.path;
                if (dir) void copyAcross(tab, names.map((n) => within(path!, n)), to, folder === null ? dir : within(dir, folder));
              })
            }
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
          <li className="files-none">{filter ? "Nothing here matches." : at.entries.length ? "Only hidden files here." : "This folder is empty. Drop files here to copy them into it."}</li>
        )}
        {at?.cut && <li className="files-none">There are more files than can be shown. Use the terminal to see the rest.</li>}
      </ul>
      {picked.size > 0 && (
        <div className="files-picked">
          <span className="grow">{plural(picked.size, "item")} selected</span>
          {target && <Button small tone={mine || !side ? "primary" : "plain"} title={`${target.tab.hostId ? target.dir : pathHere(target.dir)} on ${target.name}`} onClick={() => send()}><span>Copy to {target.name}</span></Button>}
          {!here && !target && <Button small icon="download" onClick={() => void download(false)}>Download</Button>}
          <MenuButton className="icon-btn" label="More for the selected items" right items={items} />
        </div>
      )}
      {!side && transfers.length > 0 && <Transfers tabs={[tab]} />}
      {menu && <Menu at={menu} label="Files" items={items()} onClose={() => setMenu(null)} />}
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
      // Select the name without its extension, as the Finder and File Explorer do.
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

/** How a copy is doing, in a few words. */
function progress(t: Transfer): string {
  if (t.state === "counting") return "Looking through the files";
  if (t.state === "cancelled") return "Stopped";
  if (t.state === "failed") return t.note ?? "It did not work";
  if (t.state === "done") return [t.note ?? `In ${baseName(t.dir)} on ${inPlace(t.to)}`, t.note ? "" : size(t.total)].filter(Boolean).join(", ");
  const left = t.rate > 0 ? ((t.total - t.done) / t.rate) * 1000 : 0;
  return [`${size(t.done)} of ${size(t.total)}`, t.files > 1 && plural(t.files, "file"), t.rate > 0 && `${size(t.rate)} a second`, left > 2000 && `${duration(left)} left`].filter(Boolean).join(", ");
}

/** How long a finished copy stays on the Files page, where its files are in plain sight. */
const STAYS = 10_000;

/** What is being copied, and what has been. */
export function Transfers({ tabs, brief }: { tabs: Tab[]; brief?: boolean }) {
  const all = useStore((s) => s.transfers);
  const list = tabs.flatMap((tab) => (all[tab.id] ?? NONE).map((t) => ({ tab, t })));
  const done = brief ? list.filter(({ t }) => t.state === "done").map(({ t }) => t.id).join(" ") : "";
  useEffect(() => {
    if (!done) return;
    const old = new Set(done.split(" "));
    const t = setTimeout(() => set((s) => ({ transfers: Object.fromEntries(Object.entries(s.transfers).map(([k, v]) => [k, v.filter((x) => !old.has(x.id))])) })), STAYS);
    return () => clearTimeout(t);
  }, [done]);
  if (!list.length) return null;
  const keep = (f: (t: Transfer) => boolean) => set((s) => ({ transfers: { ...s.transfers, ...Object.fromEntries(tabs.map((x) => [x.id, (s.transfers[x.id] ?? []).filter(f)])) } }));
  return (
    <section className={cx("transfers", brief && "transfers-brief")} aria-label="Copies">
      <ul>
        {list.map(({ tab, t }) => (
          <li key={t.id} className={cx(t.state === "failed" && "bad")}>
            <span className="grow">
              <strong>{t.name}</strong>
              <small role={isBusy(t) ? undefined : "status"}>{progress(t)}</small>
            </span>
            {t.state === "done" && !t.upload && <Button small tone="ghost" onClick={() => void attempt(ipc.call("files_reveal", { id: link(tab.id).live, transfer: t.id }))}>{REVEAL}</Button>}
            {isBusy(t) ? (
              <Button small onClick={() => void attempt(ipc.call("files_cancel", { id: link(tab.id).live, transfer: t.id }))}>Stop<span className="unseen"> copying {t.name}</span></Button>
            ) : (
              <IconButton icon="close" size={13} label={`Clear ${t.name}`} onClick={() => keep((x) => x.id !== t.id)} />
            )}
            {isBusy(t) && <progress max={t.total || 1} value={t.state === "counting" ? undefined : t.done} aria-label={`Copying ${t.name}`} />}
          </li>
        ))}
      </ul>
      {!brief && list.filter(({ t }) => !isBusy(t)).length > 1 && <button type="button" className="link" onClick={() => keep(isBusy)}>Clear finished</button>}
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
  return [mine, ...here].find((t) => t?.pane.kind === "files" && t.state === "connected" && t.hostId);
}
