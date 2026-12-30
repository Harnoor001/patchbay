import { type ButtonHTMLAttributes, type ReactNode, type Ref, type RefObject, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./Icon";

export const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(" ");

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: "primary" | "plain" | "ghost" | "danger";
  icon?: IconName;
  busy?: boolean;
  small?: boolean;
  ref?: Ref<HTMLButtonElement>;
}

export function Button({ tone = "plain", icon, busy, small, className, children, disabled, ...rest }: ButtonProps) {
  return (
    <button type="button" className={cx("btn", `btn-${tone}`, small && "btn-small", className)} disabled={disabled || busy} aria-busy={busy || undefined} {...rest}>
      {busy ? <span className="spinner" aria-hidden /> : icon && <Icon name={icon} size={small ? 14 : 16} />}
      {children}
    </button>
  );
}

export function IconButton({ icon, label, className, size, ...rest }: { icon: IconName; label: string; size?: number } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button type="button" className={cx("icon-btn", className)} aria-label={label} title={label} {...rest}>
      <Icon name={icon} size={size} />
    </button>
  );
}

// ---- menus ---------------------------------------------------------------------------------

export type MenuItem =
  | { label: string; icon?: IconName; mark?: ReactNode; note?: string; run: () => void; danger?: boolean; disabled?: boolean; checked?: boolean }
  | "line"
  | { heading: string };

export interface MenuAt {
  x: number;
  y: number;
  /** Align the menu's right edge to x. */
  right?: boolean;
}

export function Menu({ at, items, onClose, label }: { at: MenuAt; items: MenuItem[]; onClose: () => void; label: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: -9999, top: 0 });
  const back = useRef(document.activeElement as HTMLElement | null);

  useLayoutEffect(() => {
    // Messages and dialogs are in the top layer of the page, so a menu has to be there as well.
    ref.current!.showPopover?.();
    const { offsetWidth: w, offsetHeight: h } = ref.current!;
    setPos({
      left: Math.max(8, Math.min(at.right ? at.x - w : at.x, innerWidth - w - 8)),
      top: at.y + h > innerHeight - 8 ? Math.max(8, at.y - h - 36) : at.y,
    });
    const first = ref.current!.querySelector<HTMLElement>('[aria-checked="true"]:not(:disabled), [role^="menuitem"]:not(:disabled)');
    first?.focus();
  }, [at]);

  useEffect(() => {
    const away = (e: PointerEvent) => !ref.current?.contains(e.target as Node) && onClose();
    addEventListener("pointerdown", away, true);
    addEventListener("resize", onClose);
    addEventListener("blur", onClose);
    return () => {
      removeEventListener("pointerdown", away, true);
      removeEventListener("resize", onClose);
      removeEventListener("blur", onClose);
    };
  }, [onClose]);

  const keys = (e: React.KeyboardEvent) => {
    const all = [...ref.current!.querySelectorAll<HTMLElement>('[role^="menuitem"]:not(:disabled)')];
    const i = all.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") all[(i + 1) % all.length]?.focus();
    else if (e.key === "ArrowUp") all[(i - 1 + all.length) % all.length]?.focus();
    else if (e.key === "Home") all[0]?.focus();
    else if (e.key === "End") all.at(-1)?.focus();
    else if (e.key === "Escape" || e.key === "Tab") {
      onClose();
      back.current?.focus();
    } else if (e.key.length === 1 && /\S/.test(e.key)) {
      all.find((x) => x.textContent?.trim().toLowerCase().startsWith(e.key.toLowerCase()))?.focus();
      return;
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  // Inside an open <dialog> the menu must live in the dialog, or it would be underneath it.
  const home = document.querySelector("dialog[open]:last-of-type") ?? document.body;
  return createPortal(
    <div ref={ref} className="menu" role="menu" popover="manual" aria-label={label} style={pos} onKeyDown={keys} onContextMenu={(e) => e.preventDefault()}>
      {items.map((it, i) =>
        it === "line" ? (
          <hr key={i} />
        ) : "heading" in it ? (
          <div key={i} className="menu-heading">{it.heading}</div>
        ) : (
          <button
            key={i}
            type="button"
            role={it.checked === undefined ? "menuitem" : "menuitemradio"}
            aria-checked={it.checked}
            className={cx(it.danger && "danger")}
            disabled={it.disabled}
            onClick={() => {
              onClose();
              back.current?.focus();
              it.run();
            }}
          >
            <span className="menu-mark">{it.mark ?? (it.icon && <Icon name={it.icon} size={15} />)}</span>
            <span className="menu-label">{it.label}</span>
            {it.note && <span className="menu-note">{it.note}</span>}
            {it.checked && <Icon name="check" size={14} />}
          </button>
        ),
      )}
    </div>,
    home,
  );
}

/** A button that opens a menu under itself. */
export function MenuButton({ items, label, children, className, right, ...rest }: { items: () => MenuItem[]; label: string; right?: boolean } & ButtonHTMLAttributes<HTMLButtonElement>) {
  const [at, setAt] = useState<MenuAt | null>(null);
  return (
    <>
      <button
        type="button"
        className={className}
        aria-haspopup="menu"
        aria-expanded={!!at}
        aria-label={label}
        title={children ? undefined : label}
        {...rest}
        onClick={(e) => {
          e.stopPropagation();
          const r = e.currentTarget.getBoundingClientRect();
          setAt(at ? null : { x: right ? r.right : r.left, y: r.bottom + 4, right });
        }}
      >
        {children ?? <Icon name="more" />}
      </button>
      {at && <Menu at={at} items={items()} onClose={() => setAt(null)} label={label} />}
    </>
  );
}

// ---- dialogs -------------------------------------------------------------------------------

export function Dialog({ title, children, onClose, side, footer, busy }: { title: string; children: ReactNode; onClose: () => void; side?: boolean; footer?: ReactNode; busy?: boolean }) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const d = ref.current!;
    if (!d.open) d.showModal();
    // The browser would pick the close button. Start in the first field, or on the safe answer.
    d.querySelector<HTMLElement>(".dialog-body :is(input:not([type=radio]), select, textarea), footer button")?.focus();
    return () => d.close();
  }, []);
  return (
    <dialog
      ref={ref}
      className={side ? "sheet" : "dialog"}
      aria-labelledby={id}
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) onClose();
      }}
    >
      <header>
        <h2 id={id}>{title}</h2>
        <IconButton icon="close" label="Close" onClick={onClose} disabled={busy} />
      </header>
      <div className="dialog-body">{children}</div>
      {footer && <footer>{footer}</footer>}
    </dialog>
  );
}

export interface Confirmation {
  title: string;
  body: ReactNode;
  action: string;
  danger?: boolean;
  run: () => void | Promise<void>;
}

export function Confirm({ title, body, action, danger, run, onClose }: Confirmation & { onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <Dialog
      title={title}
      onClose={onClose}
      busy={busy}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button
            tone={danger ? "danger" : "primary"}
            busy={busy}
            onClick={async () => {
              setBusy(true);
              await run();
              onClose();
            }}
          >
            {action}
          </Button>
        </>
      }
    >
      <div className="prose">{body}</div>
    </Dialog>
  );
}

// ---- form parts ----------------------------------------------------------------------------

export function Field({ label, hint, error, children, wide }: { label: string; hint?: ReactNode; error?: string | null; children: (id: string, describedBy?: string) => ReactNode; wide?: boolean }) {
  const id = useId();
  const note = error || hint;
  return (
    <div className={cx("field", wide && "field-wide", error && "field-bad")}>
      <label htmlFor={id}>{label}</label>
      {children(id, note ? `${id}-note` : undefined)}
      {note && <p id={`${id}-note`} className="field-note" role={error ? "alert" : undefined}>{note}</p>}
    </div>
  );
}

export function Segmented<T extends string>({ value, options, onChange, label }: { value: T; options: { value: T; label: string }[]; onChange: (v: T) => void; label: string }) {
  const name = useId();
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <label key={o.value} className={cx(o.value === value && "on")}>
          <input type="radio" name={name} checked={o.value === value} onChange={() => onChange(o.value)} />
          {o.label}
        </label>
      ))}
    </div>
  );
}

export function Check({ checked, onChange, children, disabled }: { checked: boolean; onChange: (v: boolean) => void; children: ReactNode; disabled?: boolean }) {
  return (
    <label className="check">
      <input type="checkbox" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span>{children}</span>
    </label>
  );
}

/** For things that are on or off right now, such as an open port. */
export function Switch({ on, onChange, label, disabled }: { on: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" className="switch" aria-checked={on} aria-label={label} disabled={disabled} onClick={() => onChange(!on)}>
      <i />
    </button>
  );
}

export function SecretInput({ id, value, onChange, placeholder, autoFocus, describedBy, visible, label }: { id?: string; value: string; onChange: (v: string) => void; placeholder?: string; autoFocus?: boolean; describedBy?: string; visible?: boolean; label?: string }) {
  const [shown, setShown] = useState(false);
  return (
    <div className="secret">
      <input
        id={id}
        className="input"
        type={visible || shown ? "text" : "password"}
        value={value}
        placeholder={placeholder}
        autoFocus={autoFocus}
        aria-describedby={describedBy}
        aria-label={label}
        // Keeps the browser engine from learning, suggesting or correcting it.
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
      />
      {!visible && <IconButton icon={shown ? "eyeOff" : "eye"} label={shown ? "Hide" : "Show"} onClick={() => setShown(!shown)} />}
    </div>
  );
}

/** Confirms a copy where the eye already is: on the button that was pressed. */
export function CopyButton({ copy, children, tone, icon = "copy", small }: { copy: () => Promise<boolean>; children: ReactNode; tone?: ButtonProps["tone"]; icon?: IconName | null; small?: boolean }) {
  const [done, setDone] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <Button
      tone={tone}
      small={small}
      icon={icon ? (done ? "check" : icon) : undefined}
      onClick={async () => {
        if (!(await copy())) return;
        setDone(true);
        clearTimeout(timer.current);
        timer.current = window.setTimeout(() => setDone(false), 1800);
      }}
    >
      <span className="swap" aria-live="polite">
        <span className={cx(done && "off")}>{children}</span>
        <span className={cx(!done && "off")}>Copied</span>
      </span>
    </Button>
  );
}

export function useSize(ref: RefObject<HTMLElement | null>, f: () => void) {
  const latest = useRef(f);
  latest.current = f;
  useEffect(() => {
    if (!ref.current) return;
    const o = new ResizeObserver(() => latest.current());
    o.observe(ref.current);
    return () => o.disconnect();
  }, [ref]);
}
