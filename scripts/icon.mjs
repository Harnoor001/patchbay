// Draws the app icon and hands it to `tauri icon`. Run with: node scripts/icon.mjs
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { webkit } from "playwright-core";

const jack = (x, y, plugged) => `
  <g transform="translate(${x} ${y}) scale(.8)">
    <circle cy="14" r="124" fill="#030716" opacity=".45" filter="url(#soft)"/>
    <circle r="122" fill="url(#metal)"/>
    <circle r="101" fill="#141828"/>
    <circle r="82" fill="#05070f" stroke="#ffbf3f" stroke-width="27"/>
    ${plugged ? `<circle r="88" fill="#ffbf3f"/><circle r="88" fill="url(#gloss)"/><circle r="22" fill="#10131f" opacity=".75"/>` : ""}
  </g>`;
const cord = "M322 324C322 806 702 236 702 700";
const line = (width, colour, more = "") => `<path d="${cord}" stroke="${colour}" stroke-width="${width}" ${more}/>`;
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <linearGradient id="p" x2="0" y2="1"><stop stop-color="#3357b8"/><stop offset=".5" stop-color="#1b3485"/><stop offset="1" stop-color="#0f1f5c"/></linearGradient>
    <linearGradient id="metal" x2="0" y2="1"><stop stop-color="#fdfdfe"/><stop offset=".48" stop-color="#a9adb9"/><stop offset="1" stop-color="#5d6271"/></linearGradient>
    <radialGradient id="gloss" cx=".36" cy=".28" r=".85"><stop stop-color="#fff" stop-opacity=".62"/><stop offset=".42" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".38"/></radialGradient>
    <filter id="s" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="14" stdDeviation="14" flood-opacity=".34"/></filter>
    <filter id="soft" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="16"/></filter>
    <clipPath id="c"><rect x="100" y="100" width="824" height="824" rx="186"/></clipPath>
  </defs>
  <rect x="100" y="100" width="824" height="824" rx="186" fill="url(#p)" filter="url(#s)"/>
  <g clip-path="url(#c)">
    ${jack(702, 324, false)}${jack(322, 700, false)}${jack(322, 324, false)}${jack(702, 700, false)}
    <g fill="none" stroke-linecap="round">
      ${line(92, "#030716", 'opacity=".5" transform="translate(0 34)" filter="url(#soft)"')}
      ${line(86, "#7a4d06")}
      ${line(70, "#ffbf3f", 'transform="translate(0 -3)"')}
      ${line(70, "#2a1a02", 'stroke-dasharray="7 15" stroke-linecap="butt" opacity=".2"')}
      ${line(11, "#fff2cf", 'transform="translate(16 -10)" opacity=".75"')}
    </g>
    ${jack(322, 324, true)}${jack(702, 700, true)}
  </g>
  <rect x="103" y="103" width="818" height="818" rx="183" fill="none" stroke="#fff" stroke-width="5" opacity=".16"/>
</svg>`;
const dir = mkdtempSync(join(tmpdir(), "patchbay-icon-"));
const browser = await webkit.launch();
const page = await browser.newPage({ viewport: { width: 1024, height: 1024 } });
await page.setContent(`<body style="margin:0;background:transparent">${svg}`);
await page.screenshot({ path: join(dir, "icon.png"), omitBackground: true });
await browser.close();
execFileSync("npx", ["tauri", "icon", join(dir, "icon.png"), "-o", join(dir, "all")], { stdio: "ignore" });
// It also makes icons for phones and shops, which this app does not have.
for (const f of ["32x32.png", "128x128.png", "128x128@2x.png", "icon.icns", "icon.ico", "icon.png"]) copyFileSync(join(dir, "all", f), join("src-tauri/icons", f));
rmSync(dir, { recursive: true });
