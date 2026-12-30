import { useEffect, useRef } from "react";
import { create } from "zustand";
import { dismissToast, set, useStore } from "../lib/store";
import { connectHost } from "../terminal/sessions";
import { Icon } from "./Icon";
import { Cursor } from "./Cursor";
import { type Confirmation, Confirm, Dialog, IconButton, cx } from "./ui";

const useConfirm = create<{ c: Confirmation | null }>(() => ({ c: null }));

/** Asks before doing something that cannot be undone. */
export const ask = (c: Confirmation) => useConfirm.setState({ c });

export function Overlays() {
  const c = useConfirm((s) => s.c);
  return (
    <>
      {c && <Confirm {...c} onClose={() => useConfirm.setState({ c: null })} />}
      <PickKey />
      <Toasts />
    </>
  );
}

function PickKey() {
  const hostId = useStore((s) => s.pickKeyFor);
  const snap = useStore((s) => s.snap);
  const host = snap?.hosts.find((h) => h.id === hostId);
  if (!host || !snap) return null;
  const close = () => set({ pickKeyFor: null });
  return (
    <Dialog title={`Connect to ${host.name} with`} onClose={close}>
      <p className="muted">For this connection only. The host keeps its own key.</p>
      <ul className="pick-list">
        {snap.keys.filter((k) => !k.hidden && (k.hasPrivate || k.inAgent)).map((k) => (
          <li key={k.id}>
            <button
              type="button"
              onClick={() => {
                close();
                void connectHost(host.id, { keyId: k.id, another: true });
              }}
            >
              <Cursor cord={k.cord} state="live" />
              <span className="grow">
                <strong>{k.name}</strong>
                {k.description && <small>{k.description}</small>}
              </span>
              <Icon name="right" />
            </button>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

function Toasts() {
  const toasts = useStore((s) => s.toasts);
  // The newest lines of a terminal, and what to do when it ends, are at the bottom.
  const top = useStore((s) => s.view === "sessions");
  const ref = useRef<HTMLDivElement>(null);
  const newest = toasts.at(-1)?.id;
  // A modal dialog covers everything else, so each new message is lifted above it again.
  useEffect(() => {
    if (!newest || !ref.current?.showPopover) return;
    if (ref.current.matches(":popover-open")) ref.current.hidePopover();
    ref.current.showPopover();
  }, [newest]);
  return (
    <div className={cx("toasts", top && "toasts-top")} ref={ref} popover="manual" role="status" aria-live="polite" onMouseDown={(e) => e.preventDefault() /* The keyboard stays in the terminal. */}>
      {toasts.map((t) => (
        <div key={t.id} className={`toast toast-${t.tone}`}>
          {t.tone === "error" && <Icon name="alert" />}
          <div className="grow">
            <p>{t.message}</p>
            {t.hint && <p className="toast-hint">{t.hint}</p>}
          </div>
          {t.action && (
            <button
              type="button"
              className="toast-action"
              onClick={() => {
                dismissToast(t.id);
                t.action!.run();
              }}
            >
              {t.action.label}
            </button>
          )}
          <IconButton icon="close" label="Dismiss" size={14} onClick={() => dismissToast(t.id)} />
        </div>
      ))}
    </div>
  );
}
