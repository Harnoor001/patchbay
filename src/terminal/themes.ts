import type { ITheme } from "@xterm/xterm";
import type { Finish } from "../lib/types";

// The other palettes are the work of their projects, all published under the MIT licence:
// Solarized (Ethan Schoonover), Gruvbox (Pavel Pertsev), Catppuccin, Rosé Pine, and One (Atom).
// See THIRD-PARTY.md.

type Colours = [background: string, foreground: string, cursor: string, selection: string, normal: string, bright: string];

const NAMES = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"] as const;

function theme([background, foreground, cursor, selection, normal, bright]: Colours): ITheme {
  const out: Record<string, string> = { background, foreground, cursor, cursorAccent: background, selectionBackground: selection, selectionInactiveBackground: selection };
  normal.split(" ").forEach((c, i) => (out[NAMES[i]] = `#${c}`));
  bright.split(" ").forEach((c, i) => (out[`bright${NAMES[i][0].toUpperCase()}${NAMES[i].slice(1)}`] = `#${c}`));
  return out;
}

export const PALETTES: { id: string; name: string; dark: ITheme; light: ITheme }[] = [
  {
    id: "patchbay", name: "Patchbay",
    dark: theme(["#0a1024", "#e4e8f2", "#e4e8f2", "#2f4175", "2a3145 f28885 73c076 deb866 76acfc d98cd2 53bdc3 cdd3e0", "7f89a3 ffa8a5 96dc98 f6d38a 97c9ff f3abec 7ed9de f2f5fb"]),
    light: theme(["#fbfcff", "#1a2036", "#1a2036", "#c6d5fb", "1a2036 a43a3d 1e7729 825c00 2a61b1 8e4088 00747b 5f677c", "4c5468 872b2f 10611d 6a4900 1d4e93 743170 005e64 2c3348"]),
  },
  {
    id: "solarized", name: "Solarized",
    dark: theme(["#002b36", "#839496", "#93a1a1", "#0b4452", "073642 dc322f 859900 b58900 268bd2 d33682 2aa198 eee8d5", "586e75 cb4b16 859900 b58900 268bd2 6c71c4 2aa198 fdf6e3"]),
    light: theme(["#fdf6e3", "#657b83", "#586e75", "#e4ddc8", "073642 dc322f 859900 b58900 268bd2 d33682 2aa198 93a1a1", "586e75 cb4b16 859900 b58900 268bd2 6c71c4 2aa198 657b83"]),
  },
  {
    id: "gruvbox", name: "Gruvbox",
    dark: theme(["#282828", "#ebdbb2", "#ebdbb2", "#504945", "282828 cc241d 98971a d79921 458588 b16286 689d6a a89984", "928374 fb4934 b8bb26 fabd2f 83a598 d3869b 8ec07c ebdbb2"]),
    light: theme(["#fbf1c7", "#3c3836", "#3c3836", "#d5c4a1", "3c3836 cc241d 98971a d79921 458588 b16286 689d6a 7c6f64", "928374 9d0006 79740e b57614 076678 8f3f71 427b58 3c3836"]),
  },
  {
    id: "catppuccin", name: "Catppuccin",
    dark: theme(["#1e1e2e", "#cdd6f4", "#f5e0dc", "#45475a", "45475a f38ba8 a6e3a1 f9e2af 89b4fa f5c2e7 94e2d5 bac2de", "585b70 f38ba8 a6e3a1 f9e2af 89b4fa f5c2e7 94e2d5 a6adc8"]),
    light: theme(["#eff1f5", "#4c4f69", "#dc8a78", "#ccd0da", "5c5f77 d20f39 40a02b df8e1d 1e66f5 ea76cb 179299 6c6f85", "6c6f85 d20f39 40a02b df8e1d 1e66f5 ea76cb 179299 4c4f69"]),
  },
  {
    id: "rose-pine", name: "Ros\u00e9 Pine",
    dark: theme(["#191724", "#e0def4", "#e0def4", "#403d52", "26233a eb6f92 31748f f6c177 9ccfd8 c4a7e7 ebbcba e0def4", "6e6a86 eb6f92 31748f f6c177 9ccfd8 c4a7e7 ebbcba e0def4"]),
    light: theme(["#faf4ed", "#575279", "#575279", "#dfdad9", "f2e9e1 b4637a 286983 ea9d34 56949f 907aa9 d7827e 575279", "9893a5 b4637a 286983 ea9d34 56949f 907aa9 d7827e 575279"]),
  },
  {
    id: "one", name: "One",
    dark: theme(["#282c34", "#abb2bf", "#528bff", "#3e4451", "282c34 e06c75 98c379 e5c07b 61afef c678dd 56b6c2 abb2bf", "5c6370 e06c75 98c379 e5c07b 61afef c678dd 56b6c2 ffffff"]),
    light: theme(["#fafafa", "#383a42", "#526fff", "#e5e5e6", "383a42 e45649 50a14f c18401 4078f2 a626a4 0184bc 696c77", "a0a1a7 e45649 50a14f c18401 4078f2 a626a4 0184bc 383a42"]),
  },
];

/** Patchbay's own palette sits on the finish of the case. The others keep the ground their authors gave them. */
const GROUND: Record<Finish, Record<"dark" | "light", [background: string, selection: string]>> = {
  ultramarine: { dark: ["#0a1024", "#2f4175"], light: ["#fbfcff", "#c6d5fb"] },
  oxblood: { dark: ["#1b090e", "#6a2f3d"], light: ["#fffbfb", "#f8cfd6"] },
  evergreen: { dark: ["#06150f", "#27523f"], light: ["#fafdfb", "#bfe3d0"] },
  graphite: { dark: ["#0f1013", "#43464f"], light: ["#fcfcfd", "#d5d8e0"] },
};

export function terminalColours(palette: string, look: "dark" | "light", finish: Finish): ITheme {
  const p = PALETTES.find((x) => x.id === palette) ?? PALETTES[0];
  if (p !== PALETTES[0]) return p[look];
  const [background, selectionBackground] = (GROUND[finish] ?? GROUND.ultramarine)[look];
  return { ...p[look], background, cursorAccent: background, selectionBackground, selectionInactiveBackground: selectionBackground };
}
