/**
 * Every key has a colour. It is the only colour in the interface, so it always means "this key".
 * Each one has at least 3:1 against the page it is on, in light and in dark.
 */
export const CORD_NAMES = ["Cobalt", "Saffron", "Rose", "Moss", "Violet", "Teal", "Rust", "Sky"];

export const CORDS = {
  light: ["#3467eb", "#c68200", "#e0326e", "#2f9e3f", "#8b5cf6", "#0d9c94", "#dd5a12", "#1b94d1"],
  dark: ["#6a9cff", "#ffbf3f", "#ff77a9", "#84d66f", "#b795ff", "#45d3cb", "#ff8f52", "#86d3ff"],
};

/** A CSS colour for a key, or plain ink for hosts that do not use one. */
export const cordColor = (cord: number | null | undefined) => (cord == null ? "var(--ink)" : `var(--cord-${cord})`);
