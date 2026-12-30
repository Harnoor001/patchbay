// The name of a host moves from the list to the page that connects to it, instead of jumping there.

let from: DOMRect | null = null;
let left = 0;

export function leave(el: Element | null) {
  from = el?.getBoundingClientRect() ?? null;
  left = performance.now();
}

export function arrive(el: Element | null) {
  const start = from;
  from = null;
  if (!el || !start?.height || performance.now() - left > 500 || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const to = el.getBoundingClientRect();
  if (!to.height) return;
  el.animate(
    [{ transformOrigin: "0 0", transform: `translate(${start.x - to.x}px, ${start.y - to.y}px) scale(${start.height / to.height})` }, { transformOrigin: "0 0", transform: "none" }],
    { duration: 460, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
  );
}
