import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { VAULT, isMac, keyHint } from "../lib/platform";
import { type Tab, useStore } from "../lib/store";
import { session } from "../terminal/sessions";
import { Button, Field, SecretInput, cx } from "./ui";

/** Beside the cursor, while a program on the server asks for the account's password. */
export function PasswordOffer({ tab, mine }: { tab: Tab; mine: boolean }) {
  const { asks } = tab;
  const snap = useStore((s) => s.snap)!;
  const host = snap.hosts.find((h) => h.id === tab.hostId);
  const profile = host?.profiles.find((p) => p.id === tab.profileId);
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const s = session(tab.id);
  const saved = !!(profile?.hasSavedSudo || profile?.hasSavedPassword) && !asks?.refused;

  // The terminal's own measurements say where the cursor is.
  useLayoutEffect(() => {
    const el = box.current;
    const screen = s.term.element?.querySelector(".xterm-screen");
    if (!el || !asks || !screen || !el.offsetParent) return;
    const [grid, pane] = [screen.getBoundingClientRect(), el.offsetParent.getBoundingClientRect()];
    const [w, h] = [grid.width / s.term.cols, grid.height / s.term.rows];
    const [left, top] = [grid.left - pane.left, grid.top - pane.top + asks.row * h];
    const beside = left + (asks.col + 1.6) * w;
    const fits = !open && beside + el.offsetWidth < pane.width - 14;
    const under = top + h + 5;
    el.style.left = `${fits ? beside : Math.min(left, pane.width - el.offsetWidth - 14)}px`;
    el.style.top = `${fits ? top + (h - el.offsetHeight) / 2 : under + el.offsetHeight < pane.height - 6 ? under : Math.max(6, top - el.offsetHeight - 5)}px`;
  });

  const close = () => {
    setOpen(false);
    setValue("");
    s.term.focus();
  };
  const use = () => (saved ? void s.enterPassword() : setOpen(true));
  useEffect(() => {
    if (!mine || !asks) return;
    const go = () => !open && use();
    addEventListener("patchbay:password", go);
    return () => removeEventListener("patchbay:password", go);
  });

  if (!asks || !host || !profile) return null;
  if (!open) {
    return (
      <div ref={box} className="offer">
        <button type="button" className={cx("offer-btn", asks.refused && "offer-bad")} aria-keyshortcuts={isMac ? "Meta+Enter" : "Control+Shift+Enter"} onClick={use}>
          {saved ? "Enter saved password" : asks.refused ? "Not accepted. Try another password\u2026" : "Save password\u2026"}
          <kbd aria-hidden>{keyHint("enter-password")}</kbd>
        </button>
      </div>
    );
  }
  const send = () => {
    if (!value) return;
    void s.enterPassword(value);
    close();
  };
  const keys = (e: KeyboardEvent) => {
    if (e.key === "Escape") close();
    else if (e.key === "Enter" && e.target instanceof HTMLInputElement) send();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  return (
    <div ref={box} className="offer offer-form" role="group" aria-label="Save a password" onKeyDown={keys}>
      <Field label={`Password for ${profile.username ? `${profile.username} on ` : ""}${host.name}`} hint={`Kept in ${VAULT} once it is accepted. Next time, one click enters it.`}>
        {(id, d) => <SecretInput id={id} describedBy={d} value={value} autoFocus onChange={setValue} />}
      </Field>
      <div className="row">
        <Button small tone="primary" disabled={!value} onClick={send}>Enter and save</Button>
        <Button small tone="ghost" onClick={close}>Cancel</Button>
      </div>
    </div>
  );
}
