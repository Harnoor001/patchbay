import type { Finish } from "./types";

export const FINISHES: { id: Finish; name: string }[] = [
  { id: "ultramarine", name: "Ultramarine" },
  { id: "oxblood", name: "Oxblood" },
  { id: "evergreen", name: "Evergreen" },
  { id: "graphite", name: "Graphite" },
];

export const SIZES = [80, 90, 100, 110, 120, 130, 140, 150, 160];

export const nextSize = (now: number, by: number) => (by > 0 ? SIZES.find((x) => x > now) : SIZES.findLast((x) => x < now)) ?? now;
