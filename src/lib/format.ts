const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

export function ago(t: number | null, now = Date.now()): string {
  if (!t) return "Never";
  const d = now - t;
  if (d < MIN) return "Just now";
  if (d < HOUR) return `${Math.floor(d / MIN)} min ago`;
  const then = new Date(t);
  const today = new Date(now);
  if (then.toDateString() === today.toDateString()) return `${Math.floor(d / HOUR)} h ago`;
  if (then.toDateString() === new Date(now - DAY).toDateString()) return "Yesterday";
  if (d < 6 * DAY) return then.toLocaleDateString("en-GB", { weekday: "long" });
  return then.toLocaleDateString("en-GB", {
    day: "numeric",
    month: "short",
    year: then.getFullYear() === today.getFullYear() ? undefined : "numeric",
  });
}

export function date(t: number | null): string {
  if (!t) return "Unknown";
  return new Date(t).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" });
}

export function duration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h} h ${m % 60} min` : `${Math.floor(h / 24)} d ${h % 24} h`;
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

export function list(items: string[]): string {
  if (items.length < 2) return items[0] ?? "";
  return `${items.slice(0, -1).join(", ")} and ${items.at(-1)}`;
}

/** A time in a list: the hour for this year, the year for older things. */
export function stamp(t: number | null, now = new Date()): string {
  if (!t) return "";
  const d = new Date(t);
  const day = { day: "numeric", month: "short" } as const;
  return d.getFullYear() === now.getFullYear() ? d.toLocaleString("en-GB", { ...day, hour: "2-digit", minute: "2-digit" }) : d.toLocaleDateString("en-GB", { ...day, year: "numeric" });
}
