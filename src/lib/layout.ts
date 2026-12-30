// How the panes of one tab share its space: a pane, or a split with something on each side.

export type Layout = string | { dir: "row" | "column"; at: number; a: Layout; b: Layout };

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Where a divider is. `path` leads to its split: "" is the outermost, "ab" is a's b. */
export interface Divider extends Box {
  path: string;
  dir: "row" | "column";
  /** The space that the split as a whole takes. */
  whole: Box;
}

const clamp = (n: number) => Math.min(0.85, Math.max(0.15, n));

/** Every pane, in reading order. */
export const panes = (l: Layout): string[] => (typeof l === "string" ? [l] : [...panes(l.a), ...panes(l.b)]);

/** Puts a new pane to the right of another, or below it. `at` is the older pane's share. */
export function split(l: Layout, beside: string, add: string, dir: "row" | "column", at = 0.5): Layout {
  if (typeof l === "string") return l === beside ? { dir, at: clamp(at), a: l, b: add } : l;
  return { ...l, a: split(l.a, beside, add, dir, at), b: split(l.b, beside, add, dir, at) };
}

/** Takes a pane out and gives its space to its neighbour. */
export function without(l: Layout, gone: string): Layout | null {
  if (typeof l === "string") return l === gone ? null : l;
  const a = without(l.a, gone);
  const b = without(l.b, gone);
  return a && b ? { ...l, a, b } : (a ?? b);
}

export function resize(l: Layout, path: string, at: number): Layout {
  if (typeof l === "string") return l;
  if (!path) return { ...l, at: clamp(at) };
  const side = path[0] as "a" | "b";
  return { ...l, [side]: resize(l[side], path.slice(1), at) };
}

/** Places for every pane and divider, as shares of the whole from 0 to 1. */
export function place(l: Layout, box: Box = { x: 0, y: 0, w: 1, h: 1 }, path = ""): { boxes: Record<string, Box>; dividers: Divider[] } {
  if (typeof l === "string") return { boxes: { [l]: box }, dividers: [] };
  const row = l.dir === "row";
  const first = row ? { ...box, w: box.w * l.at } : { ...box, h: box.h * l.at };
  const second = row ? { ...box, x: box.x + first.w, w: box.w - first.w } : { ...box, y: box.y + first.h, h: box.h - first.h };
  const a = place(l.a, first, `${path}a`);
  const b = place(l.b, second, `${path}b`);
  const line: Divider = { path, dir: l.dir, whole: box, x: second.x, y: second.y, w: row ? 0 : box.w, h: row ? box.h : 0 };
  return { boxes: { ...a.boxes, ...b.boxes }, dividers: [line, ...a.dividers, ...b.dividers] };
}
