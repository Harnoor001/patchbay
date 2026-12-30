import type { ITheme } from "@xterm/xterm";

export const TERMINAL_THEMES: Record<"dark" | "light", ITheme> = {
  dark: {
    background: "#0d1717", foreground: "#dfe6e5", cursor: "#dfe6e5", cursorAccent: "#0d1717",
    selectionBackground: "#3b5450", selectionInactiveBackground: "#2a3b39",
    black: "#26302e", red: "#f28885", green: "#73c076", yellow: "#deb866", blue: "#76acfc", magenta: "#d98cd2", cyan: "#53bdc3", white: "#cad3d1",
    brightBlack: "#778380", brightRed: "#ffa8a5", brightGreen: "#96dc98", brightYellow: "#f6d38a", brightBlue: "#97c9ff", brightMagenta: "#f3abec", brightCyan: "#7ed9de", brightWhite: "#eef3f2",
  },
  light: {
    background: "#f8fbf9", foreground: "#152220", cursor: "#152220", cursorAccent: "#f8fbf9",
    selectionBackground: "#bcd3cc", selectionInactiveBackground: "#d9e5e1",
    black: "#152220", red: "#a43a3d", green: "#1e7729", yellow: "#825c00", blue: "#2a61b1", magenta: "#8e4088", cyan: "#00747b", white: "#606c69",
    brightBlack: "#4d5855", brightRed: "#872b2f", brightGreen: "#10611d", brightYellow: "#6a4900", brightBlue: "#1d4e93", brightMagenta: "#743170", brightCyan: "#005e64", brightWhite: "#2d3836",
  },
};
