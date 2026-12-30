import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1427, strictPort: true, host: "127.0.0.1" },
  // Inlined files become data: addresses, which the content policy refuses.
  build: { target: "safari16", assetsInlineLimit: 0, chunkSizeWarningLimit: 1500 },
  test: { include: ["src/**/*.test.ts"] },
} as never);
