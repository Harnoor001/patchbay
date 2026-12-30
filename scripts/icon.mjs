// Draws the app icon and hands it to `tauri icon`. Run with: node scripts/icon.mjs
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { webkit } from "playwright-core";

const font = readFileSync("node_modules/@fontsource-variable/mona-sans/files/mona-sans-latin-wght-normal.woff2").toString("base64");
// The first letter of the name with a cursor after it, the way every host stands in the app.
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <filter id="s" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="12" stdDeviation="13" flood-opacity=".3"/></filter>
  </defs>
  <rect x="100" y="100" width="824" height="824" rx="186" fill="#0f0f0f" filter="url(#s)"/>
  <rect x="102" y="102" width="820" height="820" rx="184" fill="none" stroke="#fff" stroke-width="4" opacity=".14"/>
  <text x="211" y="686" font-family="Mona" font-weight="560" font-size="490" letter-spacing="-12" fill="#fff">P</text>
  <rect x="559" y="329" width="222" height="357" rx="14" fill="#ffbf3f"/>
</svg>`;
const dir = mkdtempSync(join(tmpdir(), "patchbay-icon-"));
const browser = await webkit.launch();
const page = await browser.newPage({ viewport: { width: 1024, height: 1024 } });
await page.setContent(`<style>@font-face{font-family:Mona;font-weight:200 900;src:url(data:font/woff2;base64,${font})}</style><body style="margin:0;background:transparent">${svg}`);
await page.evaluate(() => document.fonts.load('560 490px Mona', "P"));
await page.screenshot({ path: join(dir, "icon.png"), omitBackground: true });
await browser.close();
execFileSync("npx", ["tauri", "icon", join(dir, "icon.png"), "-o", join(dir, "all")], { stdio: "ignore" });
// It also makes icons for phones and shops, which this app does not have.
for (const f of ["32x32.png", "128x128.png", "128x128@2x.png", "icon.icns", "icon.ico", "icon.png"]) copyFileSync(join(dir, "all", f), join("src-tauri/icons", f));
rmSync(dir, { recursive: true });
