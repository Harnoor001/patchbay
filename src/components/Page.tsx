import { type CSSProperties, type KeyboardEvent as ReactKeyEvent, type MouseEvent, type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { Cursor, type CursorState } from "./Cursor";
import { isMac } from "../lib/platform";
import { cx } from "./ui";

export interface Name {
  id: string;
  name: string;
  cord?: number | null;
  /** Null for names that open nothing: their cursor only shows which one is chosen. */
  state?: CursorState | null;
  /** Beside the name: which key, which address, or what is wrong. */
  note?: ReactNode;
  /** A second line of the note, left out when there are many names. */
  more?: ReactNode;
  /** What a screen reader adds to the name. */
  says?: string;
}

export interface NameGroup {
  id: string;
  /** What stands in the margin beside the first name. */
  label?: ReactNode;
  says?: string;
  names: Name[];
  empty?: string;
}

interface PageProps {
  label: string;
  groups: NameGroup[];
  /** The most rows there will be without a filter, so that names keep their size while someone types. */
  rows?: number;
  /** All names there are, for the same reason. */
  every?: string[];
  /** Whether someone picked it, or it is only the first in line. */
  picked?: boolean;
  chosen?: string;
  onChoose: (id: string) => void;
  /** Return, a double-click, or a click on a name that was picked before. */
  onOpen?: (id: string) => void;
  onMenu?: (id: string, at: { x: number; y: number }) => void;
  /** The name that is being changed where it stands. */
  renaming?: { id: string; label: string; done: (name: string | null) => void } | null;
  find?: { value: string; set: (v: string) => void; placeholder: string };
  notices?: ReactNode;
  panel: ReactNode;
  /** The panel holds text or a form, and needs half of the window. */
  wide?: boolean;
  /** Takes the place of names and panel. */
  empty?: ReactNode;
  foot?: ReactNode;
}

/** Puts the letters that were typed in full ink. */
function marked(name: string, find: string): ReactNode {
  const word = find.toLowerCase().split(/\s+/).find((w) => w && name.toLowerCase().includes(w));
  if (!word) return name;
  const at = name.toLowerCase().indexOf(word);
  return <>{name.slice(0, at)}<b>{name.slice(at, at + word.length)}</b>{name.slice(at + word.length)}</>;
}

let pen: OffscreenCanvasRenderingContext2D | null = null;

/** How wide the longest name is, with its cursor, in units of its own size. A very long one is shortened rather than making all the others small. */
function useWidth(names: string[]): number {
  const [ready, setReady] = useState(document.fonts.status === "loaded");
  useEffect(() => void document.fonts.load('520 40px "Mona Sans Variable"').then(() => setReady(true)), []);
  const text = names.join("\n");
  return useMemo(() => {
    pen ??= new OffscreenCanvas(1, 1).getContext("2d");
    if (!pen) return 12;
    pen.font = '520 100px "Mona Sans Variable"';
    const widths = text.split("\n").map((n) => pen!.measureText(n).width / 100 - n.length * 0.03);
    return Math.round(Math.min(14.5, Math.max(5, ...widths)) * 100) / 100 + 0.72;
  }, [text, ready]);
}

/** Every page is the same: names in large type, one of them chosen, and what there is to know about it. */
export function Page({ label, groups, rows, every, chosen, picked = true, onChoose, onOpen, onMenu, renaming, find, notices, panel, wide, empty, foot }: PageProps) {
  const field = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const all = groups.flatMap((g) => g.names);
  const lines = Math.max(rows ?? 0, all.length + groups.filter((g) => !g.names.length).length) + Math.max(0, groups.length - 1) * 0.55;
  const span = useWidth(every ?? all.map((n) => n.name));
  useKeys({ ids: all.map((n) => n.id), chosen, onChoose, onOpen, field, find });
  const mark = (n: Name) => (n.state !== null || n.id === chosen) && <Cursor cord={n.cord} state={n.state === null ? "live" : n.state} />;
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [chosen]);

  return (
    <div className={cx("page", wide && "page-wide")}>
      {notices}
      {empty ?? (
        <div className="page-body">
          <div ref={list} className="names" role="listbox" aria-label={label} tabIndex={0} aria-activedescendant={chosen ? `name-${chosen}` : undefined}>
            <div className={cx("names-in", lines > 10 && "names-many")} style={{ "--rows": lines, "--wide": span } as CSSProperties}>
              {groups.map((g) => (
                <section key={g.id} role="group" aria-label={g.says ?? label}>
                  <div className="names-label">{g.label}</div>
                  <div className="names-list">
                    {g.names.map((n) => (
                      <div
                        key={n.id}
                        id={`name-${n.id}`}
                        role="option"
                        aria-selected={n.id === chosen}
                        aria-label={n.says ? `${n.name}, ${n.says}` : n.name}
                        className="name"
                        onClick={() => renaming?.id !== n.id && (n.id === chosen && picked ? onOpen?.(n.id) : onChoose(n.id))}
                        onContextMenu={(e: MouseEvent) => {
                          if (!onMenu) return;
                          e.preventDefault();
                          onChoose(n.id);
                          onMenu(n.id, { x: e.clientX, y: e.clientY });
                        }}
                      >
                        {renaming?.id === n.id ? (
                          <span className="name-text"><Rename name={n.name} label={renaming.label} done={renaming.done} />{mark(n)}</span>
                        ) : <span className="name-text"><span className="name-word">{marked(n.name, find?.value ?? "")}</span>{mark(n)}</span>}
                        {(n.note || n.more) && <span className="name-note"><span>{n.note}</span>{n.more && <span className="name-more">{n.more}</span>}</span>}
                      </div>
                    ))}
                    {!g.names.length && <p className="name-none">{g.empty}</p>}
                  </div>
                </section>
              ))}
            </div>
          </div>
          <div className="panel" role="region" aria-label="Details">{panel}</div>
        </div>
      )}
      <footer className="foot">
        {find && (
          <input
            ref={field}
            className="find-name"
            type="search"
            placeholder={find.placeholder}
            aria-label={find.placeholder}
            spellCheck={false}
            autoComplete="off"
            autoCorrect="off"
            value={find.value}
            onChange={(e) => find.set(e.target.value)}
          />
        )}
        <span className="grow" />
        {foot}
      </footer>
    </div>
  );
}

function Rename({ name, label, done }: { name: string; label: string; done: (name: string | null) => void }) {
  const left = useRef(false);
  const end = (v: string | null) => {
    if (left.current) return;
    left.current = true;
    done(v && v !== name ? v : null);
  };
  return (
    <input
      className="name-input"
      aria-label={label}
      defaultValue={name}
      maxLength={80}
      autoFocus
      spellCheck={false}
      onFocus={(e) => e.target.select()}
      onBlur={(e) => end(e.target.value.trim())}
      onKeyDown={(e) => {
        if (e.key === "Enter") end(e.currentTarget.value.trim());
        if (e.key === "Escape") end(null);
      }}
    />
  );
}

/** The whole page listens, so the arrow keys and typing work without clicking anything first. */
function useKeys({ ids, chosen, onChoose, onOpen, field, find }: { ids: string[]; field: RefObject<HTMLInputElement | null> } & Pick<PageProps, "chosen" | "onChoose" | "onOpen" | "find">) {
  useEffect(() => {
    const press = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement;
      const finding = t === field.current;
      if (e.defaultPrevented || document.querySelector("dialog[open], .menu") || (!finding && t.closest("input, textarea, select"))) return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f" && (!isMac || !e.shiftKey) && field.current) {
        e.preventDefault();
        field.current.focus();
        return field.current.select();
      }
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const i = ids.indexOf(chosen ?? "");
      const to = { ArrowDown: i + 1, ArrowUp: i - 1, ...(!finding && { Home: 0, End: ids.length - 1 }) }[e.key];
      if (to !== undefined) {
        e.preventDefault();
        const id = ids[Math.max(0, Math.min(ids.length - 1, to))];
        if (id) onChoose(id);
      } else if (e.key === "Enter") {
        if (t.closest("button, a")) return;
        e.preventDefault();
        if (chosen && ids.includes(chosen)) onOpen?.(chosen);
      } else if (e.key === "Escape" && find?.value) {
        e.preventDefault();
        find.set("");
        field.current?.blur();
      } else if (e.key.length === 1 && /\S/.test(e.key) && !finding && field.current) {
        // The letter itself lands in the field, because the focus moves before it is typed.
        field.current.focus();
      }
    };
    addEventListener("keydown", press);
    return () => removeEventListener("keydown", press);
  });
}

/** The buttons at the top of the panel. */
export const Acts = ({ children }: { children: ReactNode }) => <div className="acts">{children}</div>;

export const Facts = ({ children }: { children: ReactNode }) => <dl className="facts">{children}</dl>;

export const Fact = ({ name, children }: { name: string; children: ReactNode }) => <div><dt>{name}</dt><dd>{children}</dd></div>;

/** user@machine, which may only break after the @. */
export function Address({ children }: { children: string }) {
  const at = children.lastIndexOf("@") + 1;
  return <code>{children.slice(0, at)}<wbr />{children.length - at < 27 ? <span className="whole">{children.slice(at)}</span> : children.slice(at)}</code>;
}

/** A line of text that can be changed where it stands. */
export function Editable({ value, onSave, label, placeholder, max }: { value: string; onSave: (v: string) => void; label: string; placeholder: string; max: number }) {
  const done = (e: { currentTarget: HTMLInputElement }) => e.currentTarget.value.trim() !== value && onSave(e.currentTarget.value.trim());
  const keys = (e: ReactKeyEvent<HTMLInputElement>) => {
    if (e.key === "Escape") e.currentTarget.value = value;
    if (e.key === "Enter" || e.key === "Escape") e.currentTarget.blur();
  };
  return <input key={value} className="editable" aria-label={label} placeholder={placeholder} defaultValue={value} maxLength={max} spellCheck={false} onBlur={done} onKeyDown={keys} />;
}
