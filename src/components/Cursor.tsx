import type { CSSProperties } from "react";
import { cordColor } from "../lib/cords";
import { cx } from "./ui";

export type CursorState = "idle" | "live" | "busy" | "failed";

/**
 * The cursor after a name says two things. Its colour is the key that opens the machine. Its shape is
 * the state: a line on the ground is waiting, a full block is connected, and one that rises and falls
 * is on its way.
 */
export function Cursor({ cord, state = "idle" }: { cord?: number | null; state?: CursorState }) {
  return <i className={cx("cursor", `cursor-${state}`)} style={{ "--c": cordColor(cord) } as CSSProperties} aria-hidden />;
}
