export const SIZES = [80, 90, 100, 110, 120, 130, 140, 150, 160];

export const nextSize = (now: number, by: number) => (by > 0 ? SIZES.find((x) => x > now) : SIZES.findLast((x) => x < now)) ?? now;

/** Sizes follow the interface text size, so drawings grow together with the words beside them. */
export const rem = (px: number) => `${px / 16}rem`;
