import { cx } from "./ui";

export const CORD_NAMES = ["Cobalt", "Saffron", "Rose", "Moss", "Violet", "Teal", "Rust", "Sky"];

/** A CSS colour for a key's cord, or neutral for hosts that do not use a key. */
export const cordColor = (cord: number | null | undefined) => (cord == null ? "var(--cord-none)" : `var(--cord-${cord})`);

/**
 * A socket on the panel. Empty means not connected, plugged means connected, and its colour is
 * always the colour of the key that opens the machine.
 */
export function Jack({ cord, state = "idle", size = 20 }: { cord?: number | null; state?: "idle" | "live" | "busy" | "failed" | "plug"; size?: number }) {
  return (
    <svg className={cx("jack", `jack-${state}`)} width={size} height={size} viewBox="0 0 20 20" style={{ color: cordColor(cord) }} aria-hidden>
      <circle className="jack-ring" cx="10" cy="10" r="8" />
      <circle className="jack-hole" cx="10" cy="10" r="4.6" />
      {(state === "live" || state === "plug") && <circle className="jack-pin" cx="10" cy="10" r="5.4" />}
      {(state === "live" || state === "plug") && <circle className="jack-tip" cx="10" cy="10" r="1.7" />}
      {state === "busy" && <path className="jack-busy" d="M10 2a8 8 0 0 1 8 8" />}
      {state === "failed" && <path className="jack-cross" d="m7.4 7.4 5.2 5.2m0-5.2-5.2 5.2" />}
    </svg>
  );
}

/** A patch cord between two points, hanging a little under its own weight. */
export function cordPath(x1: number, y1: number, x2: number, y2: number): string {
  const dx = Math.max(40, Math.abs(x2 - x1));
  const sag = 10 + dx * 0.06 + Math.abs(y2 - y1) * 0.05;
  return `M${x1} ${y1}C${x1 + dx * 0.5} ${y1 + sag} ${x2 - dx * 0.5} ${y2 + sag} ${x2} ${y2}`;
}
