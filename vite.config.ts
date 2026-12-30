import react from "@vitejs/plugin-react";
import type { Root } from "postcss";
import { defineConfig } from "vite";

/**
 * The stylesheet is written in pixels. Everything above a hairline is turned into rem, so one number,
 * the font size of the page, sets the size of the whole interface. "PX" is left as it is.
 */
const scalable = {
  postcssPlugin: "scalable",
  Once(css: Root) {
    if (!css.source?.input.file?.endsWith("/app.css")) return;
    const rem = (v: string) => v.replace(/(?<![\w.-])(-?\d*\.?\d+)px\b/g, (all, n) => (Math.abs(+n) <= 2 ? all : `${+n / 16}rem`));
    css.walkDecls((d) => void (d.value = rem(d.value)));
    css.walkAtRules("container", (r) => void (r.params = rem(r.params)));
  },
};

export default defineConfig({
  plugins: [react()],
  css: { postcss: { plugins: [scalable] } },
  clearScreen: false,
  server: { port: 1427, strictPort: true, host: "127.0.0.1" },
  // Inlined files become data: addresses, which the content policy refuses.
  build: { target: "safari16", assetsInlineLimit: 0, chunkSizeWarningLimit: 1500 },
  test: { include: ["src/**/*.test.ts"] },
} as never);
