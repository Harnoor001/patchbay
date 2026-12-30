// What differs between the systems Patchbay runs on: names of things, and the keys that reach the app.

const system = globalThis.navigator?.platform ?? "";
export const isMac = system.startsWith("Mac");
export const isWindows = system.startsWith("Win");

/** Where saved passwords live. */
export const VAULT = isWindows ? "Windows Credential Manager" : "Keychain";
export const REVEAL = isWindows ? "Show in File Explorer" : "Show in Finder";

/** What this computer is called, as in "this Mac". */
export const COMPUTER = isWindows ? "PC" : "Mac";

/** How a shortcut is written in menus and hints: on a Mac, and elsewhere. */
const HINTS = {
  palette: ["\u2318K", "Ctrl+Shift+K"],
  local: ["\u21e7\u2318T", "Ctrl+Shift+L"],
  copy: ["\u2318C", "Ctrl+Shift+C"],
  paste: ["\u2318V", "Ctrl+Shift+V"],
  "select-all": ["\u2318A", "Ctrl+Shift+A"],
  find: ["\u2318F", "Ctrl+Shift+F"],
  "split-right": ["\u2318D", "Ctrl+Shift+D"],
  "split-down": ["\u21e7\u2318D", "Ctrl+Shift+E"],
  files: ["\u21e7\u2318F", "Ctrl+Shift+O"],
  server: ["\u21e7\u2318I", "Ctrl+Shift+I"],
  "type-in-all": ["\u2325\u2318I", "Ctrl+Alt+Shift+I"],
  "enter-password": ["\u2318\u23ce", "Ctrl+Shift+Enter"],
} as const;
export const keyHint = (command: keyof typeof HINTS) => HINTS[command][isMac ? 0 : 1];

const MAC: Record<string, string> = {
  k: "palette", t: "palette", d: "split-right", n: "new-host", ",": "settings", w: "close-tab", r: "reconnect", b: "sidebar", f: "find", enter: "enter-password",
  "=": "zoom-in", "+": "zoom-in", "-": "zoom-out", "0": "zoom-reset", "]": "next-pane", "[": "previous-pane",
};
const MAC_SHIFT: Record<string, string> = {
  n: "new-key", t: "local", d: "split-down", f: "files", i: "server", "]": "next-tab", "[": "previous-tab", "}": "next-tab", "{": "previous-tab", "+": "zoom-in",
};

// Elsewhere Ctrl with a letter belongs to the shell, so letters take Shift as well. These few mean
// nothing to a shell, and are what Windows Terminal uses.
const CTRL: Record<string, string> = { ",": "settings", "=": "zoom-in", "+": "zoom-in", "-": "zoom-out", "0": "zoom-reset" };
const CTRL_SHIFT: Record<string, string> = {
  k: "palette", t: "palette", n: "new-host", g: "new-key", w: "close-tab", r: "reconnect", b: "sidebar", f: "find", "}": "next-tab", "{": "previous-tab",
  d: "split-right", e: "split-down", o: "files", i: "server", l: "local", enter: "enter-password",
};

const CTRL_ALT: Record<string, string> = { ArrowRight: "next-pane", ArrowLeft: "previous-pane" };

type Keys = Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "shiftKey" | "altKey" | "metaKey">;

/** The app command a key press stands for, or null when it belongs to whatever has the focus. */
export function commandFor(e: Keys, mac = isMac): string | null {
  if (e.ctrlKey && e.key === "Tab") return e.shiftKey ? "previous-tab" : "next-tab";
  if (mac) {
    if (!e.metaKey || e.ctrlKey) return null;
    if (/^[1-9]$/.test(e.key)) return `tab-${e.key}`;
    // With Option held, the key itself says more than the letter it makes.
    if (e.altKey) return e.code === "KeyI" ? "type-in-all" : null;
    return (e.shiftKey ? MAC_SHIFT : MAC)[e.key.toLowerCase()] ?? null;
  }
  if (!e.ctrlKey || e.metaKey) return null;
  // Not Ctrl+Shift: Ctrl+Shift+6 and Ctrl+Shift+2 mean something to servers and network switches.
  if (e.altKey && e.shiftKey) return e.code === "KeyI" ? "type-in-all" : null;
  if (e.altKey) return /^Digit[1-9]$/.test(e.code) ? `tab-${e.code.at(-1)}` : (CTRL_ALT[e.key] ?? null);
  return CTRL[e.key] ?? (e.shiftKey ? (CTRL_SHIFT[e.key.toLowerCase()] ?? null) : null);
}

/** The last part of a path, whichever slashes it uses. */
export const baseName = (path: string) => path.split(/[\\/]/).at(-1) ?? "";

/** Shortens the home folder to `~`. The `.ssh` folder tells where that is. */
export function tilde(path: string, sshDir: string): string {
  const home = sshDir.replace(/[\\/]\.ssh$/, "");
  return home !== sshDir && path.startsWith(home) && /^[\\/]/.test(path.slice(home.length)) ? `~${path.slice(home.length)}` : path;
}
