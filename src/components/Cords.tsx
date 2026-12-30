import { useEffect, useLayoutEffect, useRef } from "react";
import { Cable, Plug, cordColor } from "./Jack";
import { cx } from "./ui";

export interface Point {
  x: number;
  y: number;
}

export interface CordSpec {
  id: string;
  cord?: number | null;
  from: Point;
  to: Point;
  /** Whether the far end sits in its socket. A loose end shows its plug. */
  seated: boolean;
  busy?: boolean;
  live?: boolean;
  lit?: boolean;
  dim?: boolean;
  /** The one being carried by the pointer. */
  held?: boolean;
}

/** How far the belly of a cable is from where it wants to hang, and how fast it is moving. */
interface Swing {
  from: Point;
  to: Point;
  x: number;
  y: number;
  vx: number;
  vy: number;
  lit: boolean;
}

const PULL = 190;
const DRAG = 9.5;
const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
let settled = false;

const sag = (a: Point, b: Point) => 16 + Math.abs(b.x - a.x) * 0.1 + Math.abs(b.y - a.y) * 0.06;

function shape({ from: a, to: b, x, y }: Pick<Swing, "from" | "to" | "x" | "y">) {
  const dx = Math.max(36, Math.abs(b.x - a.x)) * 0.42;
  const s = sag(a, b);
  const c1 = { x: a.x + dx + x, y: a.y + s + y };
  const c2 = { x: b.x - dx + x, y: b.y + s * 0.8 + y };
  const f = (n: number) => n.toFixed(1);
  return { d: `M${f(a.x)} ${f(a.y)}C${f(c1.x)} ${f(c1.y)} ${f(c2.x)} ${f(c2.y)} ${f(b.x)} ${f(b.y)}`, turn: (Math.atan2(b.y - c2.y, b.x - c2.x) * 180) / Math.PI };
}

/**
 * The cables. They hang under their own weight, lag behind when an end is moved, and settle.
 * Light runs along one when its server sends something, so a busy machine can be seen from here.
 */
export function Cords({ cords, scale }: { cords: CordSpec[]; scale: number }) {
  const root = useRef<SVGSVGElement>(null);
  const swings = useRef(new Map<string, Swing>());
  const frame = useRef(0);

  const draw = (id: string, s: Swing) => {
    const g = root.current?.querySelector<SVGGElement>(`[data-cord="${CSS.escape(id)}"]`);
    if (!g) return;
    const { d, turn } = shape(s);
    for (const p of g.querySelectorAll(".cable > path")) p.setAttribute("d", d);
    g.querySelector(".plug")?.setAttribute("transform", `translate(${s.to.x.toFixed(1)} ${s.to.y.toFixed(1)}) rotate(${turn.toFixed(1)}) scale(${scale})`);
  };
  const run = () => {
    if (frame.current) return;
    let then = performance.now();
    const step = (now: number) => {
      const dt = Math.min(0.033, (now - then) / 1000);
      then = now;
      let moving = false;
      for (const [id, s] of swings.current) {
        if (!s.x && !s.y && !s.vx && !s.vy) continue;
        s.vx += (-PULL * s.x - DRAG * s.vx) * dt;
        s.vy += (-PULL * s.y - DRAG * s.vy) * dt;
        s.x += s.vx * dt;
        s.y += s.vy * dt;
        if (Math.hypot(s.x, s.y) < 0.15 && Math.hypot(s.vx, s.vy) < 2) s.x = s.y = s.vx = s.vy = 0;
        else moving = true;
        draw(id, s);
      }
      frame.current = moving ? requestAnimationFrame(step) : 0;
    };
    frame.current = requestAnimationFrame(step);
  };

  useLayoutEffect(() => {
    const still = calm();
    const known = swings.current;
    for (const id of known.keys()) if (!cords.some((c) => c.id === id)) known.delete(id);
    for (const c of cords) {
      let s = known.get(c.id);
      if (!s) {
        // The first time, they are let go and fall into place.
        s = { from: c.from, to: c.to, x: 0, y: still || settled || c.held ? 0 : -sag(c.from, c.to) * 1.3, vx: 0, vy: 0, lit: !!c.lit };
        known.set(c.id, s);
      } else {
        if (!still) {
          s.x -= (c.from.x + c.to.x - s.from.x - s.to.x) / 2;
          s.y -= (c.from.y + c.to.y - s.from.y - s.to.y) / 2;
          const most = 90;
          s.x = Math.max(-most, Math.min(most, s.x));
          s.y = Math.max(-most, Math.min(most, s.y));
          if (c.lit && !s.lit) s.vy += 55;
        }
        Object.assign(s, { from: c.from, to: c.to, lit: !!c.lit });
      }
      draw(c.id, s);
    }
    if (cords.length) settled = true;
    if (!still) run();
  });
  useEffect(() => () => {
    cancelAnimationFrame(frame.current);
    frame.current = 0;
  }, []);

  useEffect(() => {
    const running = new Map<string, Animation>();
    const pulse = (e: Event) => {
      const id = (e as CustomEvent<string>).detail;
      if (calm() || document.hidden || running.get(id)?.playState === "running") return;
      const light = root.current?.querySelector(`[data-cord="${CSS.escape(id)}"] .cable-light`);
      // It comes from the server, so it runs from the right to the left.
      if (light) running.set(id, light.animate([{ strokeDashoffset: "-1" }, { strokeDashoffset: "0.14" }], { duration: 760, easing: "cubic-bezier(0.45, 0, 0.55, 1)" }));
    };
    addEventListener("patchbay:traffic", pulse);
    return () => removeEventListener("patchbay:traffic", pulse);
  }, []);

  return (
    <svg className="cords" ref={root} aria-hidden>
      {cords.map((c) => (
        <g key={c.id} data-cord={c.id} className={cx("cord", c.held && "held", c.live && "live", c.busy && "busy", c.lit && "lit", c.dim && "dim", c.cord == null && "neutral")} style={{ color: cordColor(c.cord) }}>
          <Cable />
          <Cap at={c.from} scale={scale} />
          {c.seated ? <Cap at={c.to} scale={scale} /> : <Plug className={c.held ? "cord-end" : ""} />}
        </g>
      ))}
    </svg>
  );
}

/** A plug seen from the front, sitting in its socket. */
function Cap({ at, scale }: { at: Point; scale: number }) {
  return (
    <g className="cap" transform={`translate(${at.x} ${at.y}) scale(${scale})`}>
      <circle r="9.4" fill="currentColor" />
      <circle r="9.4" fill="url(#jack-gloss)" />
      <circle className="jack-tip" r="2.4" />
    </g>
  );
}
