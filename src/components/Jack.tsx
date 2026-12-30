import type { SVGProps } from "react";
import { cx } from "./ui";

export const CORD_NAMES = ["Cobalt", "Saffron", "Rose", "Moss", "Violet", "Teal", "Rust", "Sky"];

/** A CSS colour for a key's cord, or neutral for hosts that do not use a key. */
export const cordColor = (cord: number | null | undefined) => (cord == null ? "var(--cord-none)" : `var(--cord-${cord})`);

/** Sizes follow the interface text size, so drawings grow together with the words beside them. */
export const rem = (px: number) => `${px / 16}rem`;

/** The metal and the shine that every socket and plug is drawn with. Once per page. */
export function JackDefs() {
  return (
    <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden>
      <defs>
        <linearGradient id="jack-metal" x2="0" y2="1">
          <stop stopColor="#fdfdfe" />
          <stop offset="0.48" stopColor="#a9adb9" />
          <stop offset="1" stopColor="#656a78" />
        </linearGradient>
        <radialGradient id="jack-gloss" cx="0.36" cy="0.28" r="0.85">
          <stop stopColor="#fff" stopOpacity="0.62" />
          <stop offset="0.42" stopColor="#fff" stopOpacity="0" />
          <stop offset="1" stopColor="#000" stopOpacity="0.38" />
        </radialGradient>
        <linearGradient id="jack-sleeve" x2="0" y2="1">
          <stop stopColor="#fff" stopOpacity="0.5" />
          <stop offset="0.4" stopColor="#fff" stopOpacity="0" />
          <stop offset="1" stopColor="#000" stopOpacity="0.45" />
        </linearGradient>
      </defs>
    </svg>
  );
}

/**
 * A socket on the panel. Empty means not connected, plugged means connected, and its colour is
 * always the colour of the key that opens the machine.
 */
export function Jack({ cord, state = "idle", size = 20 }: { cord?: number | null; state?: "idle" | "live" | "busy" | "failed" | "plug"; size?: number }) {
  const full = state === "live" || state === "plug";
  return (
    <svg className={cx("jack", `jack-${state}`)} viewBox="0 0 20 20" style={{ color: cordColor(cord), width: rem(size), height: rem(size) }} aria-hidden>
      <circle className="jack-bezel" cx="10" cy="10" r="9.4" fill="url(#jack-metal)" />
      <circle className="jack-seat" cx="10" cy="10" r="7.9" />
      <circle className="jack-ring" cx="10" cy="10" r="6.3" />
      {full && (
        <g className="jack-pin">
          <circle cx="10" cy="10" r="6.7" fill="currentColor" />
          <circle cx="10" cy="10" r="6.7" fill="url(#jack-gloss)" />
          <circle className="jack-tip" cx="10" cy="10" r="1.7" />
        </g>
      )}
      {state === "busy" && <path className="jack-turn" d="M10 3.7a6.3 6.3 0 0 1 6.3 6.3" />}
      {state === "failed" && <path className="jack-cross" d="m7.3 7.3 5.4 5.4m0-5.4-5.4 5.4" />}
    </svg>
  );
}

/** One round cable: its shadow on the panel, a dark edge, the colour, the weave, and the light along the top. */
export function Cable({ d, ...rest }: { d?: string } & SVGProps<SVGGElement>) {
  return (
    <g {...rest} className={cx("cable", rest.className)}>
      <path className="cable-shade cable-shade-far" d={d} />
      <path className="cable-shade" d={d} />
      <path className="cable-edge" d={d} />
      <path className="cable-body" d={d} />
      <path className="cable-weave" d={d} />
      <path className="cable-shine" d={d} />
      <path className="cable-light" d={d} pathLength={1} />
    </g>
  );
}

/** The loose end of a cable, pointing right from its own origin. */
export function Plug(props: SVGProps<SVGGElement>) {
  return (
    <g {...props} className={cx("plug", props.className)}>
      <rect className="plug-shade" x="-3" y="2" width="29" height="9" rx="4" />
      <rect x="13" y="-2.6" width="8" height="5.2" fill="url(#jack-metal)" />
      <path d="M20 -2.6h2.4c2.6 0 4.2 1.4 5 2.6-.8 1.2-2.4 2.6-5 2.6H20z" fill="url(#jack-metal)" />
      <path className="plug-band" d="M18.4-2.6v5.2" />
      <rect x="-4" y="-5.6" width="18" height="11.2" rx="3.4" fill="currentColor" />
      <rect x="-4" y="-5.6" width="18" height="11.2" rx="3.4" fill="url(#jack-sleeve)" />
      <path className="plug-grip" d="M1-3.4v6.8M4.4-3.4v6.8M7.8-3.4v6.8" />
    </g>
  );
}
