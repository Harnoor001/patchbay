// Draws the app icon and hands it to `tauri icon`. Run with: node scripts/icon.mjs
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { webkit } from "playwright-core";

const socket = (x, y, plugged) => `
  <circle cx="${x}" cy="${y + 7}" r="112" fill="#000" opacity=".28"/>
  <circle cx="${x}" cy="${y}" r="108" fill="#dfe8e3"/>
  <circle cx="${x}" cy="${y}" r="108" fill="none" stroke="#fff" stroke-width="5" opacity=".55"/>
  <circle cx="${x}" cy="${y}" r="67" fill="#0a1414"/>
  ${plugged ? `<circle cx="${x}" cy="${y}" r="75" fill="#f1b33a"/>` : ""}`;
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <linearGradient id="p" x2="0" y2="1"><stop stop-color="#1f3a39"/><stop offset="1" stop-color="#132525"/></linearGradient>
    <filter id="s" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="14" stdDeviation="14" flood-opacity=".34"/></filter>
    <clipPath id="c"><rect x="100" y="100" width="824" height="824" rx="186"/></clipPath>
  </defs>
  <rect x="100" y="100" width="824" height="824" rx="186" fill="url(#p)" filter="url(#s)"/>
  <g clip-path="url(#c)">
    ${socket(330, 336, true)}
    ${socket(694, 336, false)}
    ${socket(330, 688, false)}
    ${socket(694, 688, true)}
    <g fill="none" stroke-linecap="round">
      <path d="M330 336C330 706 694 378 694 688" stroke="#000" stroke-width="62" opacity=".32"/>
      <path d="M330 336C330 684 694 356 694 688" stroke="#f1b33a" stroke-width="58"/>
      <path d="M318 344C322 662 676 392 682 660" stroke="#ffd98a" stroke-width="10" opacity=".75"/>
    </g>
  </g>
  <rect x="103" y="103" width="818" height="818" rx="183" fill="none" stroke="#fff" stroke-width="5" opacity=".12"/>
</svg>`;
const dir = mkdtempSync(join(tmpdir(), "patchbay-icon-"));
const browser = await webkit.launch();
const page = await browser.newPage({ viewport: { width: 1024, height: 1024 } });
await page.setContent(`<body style="margin:0;background:transparent">${svg}`);
await page.screenshot({ path: join(dir, "icon.png"), omitBackground: true });
await browser.close();
execFileSync("npx", ["tauri", "icon", join(dir, "icon.png"), "-o", "src-tauri/icons"], { stdio: "ignore" });
rmSync(dir, { recursive: true });
