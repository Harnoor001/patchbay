// Runs the real interface, headless, against the real engine and a real SSH server.
// Each scenario gets its own throwaway home folder, so they can run side by side.
import { spawn, execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync, chmodSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, join } from "node:path";
import { fileURLToPath } from "node:url";
import * as engines from "playwright-core";

export const root = dirname(dirname(fileURLToPath(import.meta.url)));
const run = join(root, "e2e/.run");
const ui = join(run, "ui");
export const shots = join(run, "shots");
export const PASSWORD = "correct horse";
export const PASSPHRASE = "open sesame";

// The same content policy as the real app, plus the socket to the test bridge.
const { csp } = JSON.parse(readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8")).app.security;
const policy = csp.replace("connect-src ", "connect-src ws://127.0.0.1:* ");
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".woff": "font/woff" };

export function build() {
  execFileSync("npx", ["vite", "build", "--mode", "bridge", "--outDir", ui, "--emptyOutDir", "--logLevel", "error"], { cwd: root, stdio: "inherit" });
  mkdirSync(shots, { recursive: true });
}

export function serve() {
  return new Promise((ok) => {
    const s = createServer((req, res) => {
      const p = new URL(req.url, "http://x").pathname;
      const f = join(ui, p === "/" ? "index.html" : p);
      if (!f.startsWith(ui) || !existsSync(f)) return res.writeHead(404).end();
      res.writeHead(200, { "content-type": TYPES[extname(f)] ?? "application/octet-stream", "content-security-policy": policy }).end(readFileSync(f));
    }).listen(0, "127.0.0.1", () => ok(s));
  });
}

export const CONFIG = `
Host dgx-h100
  HostName 127.0.0.1
  Port 2201
  User tester
  IdentityFile ~/.ssh/id_ed25519
Host lab
  HostName 127.0.0.1
  Port 2206
  User tester
  IdentityFile ~/.ssh/team_rsa
Host vault
  HostName 127.0.0.1
  Port 2201
  User tester
  IdentityFile ~/.ssh/locked_ed25519
Host inner
  HostName 127.0.0.1
  Port 2299
  User tester
  IdentityFile ~/.ssh/id_ed25519
  ProxyJump lab
Host *
  ServerAliveInterval 20
`;

export function scratch({ config = CONFIG, keys } = {}) {
  const home = mkdtempSync(join(tmpdir(), "patchbay-"));
  writeFileSync(join(home, ".patchbay-scratch"), "");
  const ssh = join(home, ".ssh");
  mkdirSync(ssh, { mode: 0o700 });
  for (const f of readdirSync(join(run, "ssh"))) {
    if (keys && !keys.some((k) => f === k || f === `${k}.pub`)) continue;
    cpSync(join(run, "ssh", f), join(ssh, f));
    chmodSync(join(ssh, f), f.endsWith(".pub") ? 0o644 : 0o600);
  }
  if (config) writeFileSync(join(ssh, "config"), config, { mode: 0o600 });
  return home;
}

export const apps = new Map();
let port = 14300 + Math.floor(Math.random() * 400);
const cleanups = [];
export const cleanup = async () => {
  for (const f of cleanups.reverse()) await f();
};

export async function app(browser, base, name, { home = scratch(), theme = "light", size = { width: 1200, height: 780 }, system = "MacIntel" } = {}) {
  const p = port++;
  const token = Math.random().toString(36).slice(2);
  const bridge = spawn(join(root, "target/debug/patchbay-bridge"), [home, String(p), token], { stdio: ["ignore", "pipe", "pipe"], env: { PATH: process.env.PATH } });
  const log = [];
  bridge.stderr.on("data", (d) => log.push(String(d)));
  bridge.stdout.on("data", (d) => log.push(String(d)));
  cleanups.push(() => {
    bridge.kill();
    rmSync(home, { recursive: true, force: true });
  });
  for (let i = 0; !log.join("").includes("ready"); i++) {
    if (i > 100) throw new Error(`bridge did not start: ${log.join("")}`);
    await sleep(50);
  }
  const context = await browser.newContext({ viewport: size, colorScheme: theme, deviceScaleFactor: 2 });
  // The interface behaves as on this system, whatever the tests run on.
  await context.addInitScript((s) => Object.defineProperty(navigator, "platform", { get: () => s }), system);
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  page.on("pageerror", (e) => log.push(`PAGE ERROR ${e.message}`));
  page.on("console", (m) => log.push(`console ${m.type()}: ${m.text()}`));
  await page.goto(`${base}/?port=${p}&token=${token}`);
  await page.locator(".app").waitFor({ timeout: 20_000 });
  const a = {
    page, home, log, name,
    stop: () => bridge.kill(),
    file: (f) => readFileSync(join(home, f), "utf8"),
    has: (f) => existsSync(join(home, f)),
    write: (f, t) => writeFileSync(join(home, f), t, { mode: 0o600 }),
    db: () => JSON.parse(readFileSync(join(home, "data/patchbay.json"), "utf8")),
    nav: (label) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: label }).click(),
    /** A host, key, port or command in the list of names. */
    name: (n) => page.getByRole("option", { name: typeof n === "string" ? new RegExp(`^${n}(,|$)`) : n }),
    button: (n, scope = page) => scope.getByRole("button", { name: n, exact: true }),
    shot: async (n) => {
      await page.evaluate(() => document.fonts.ready);
      await sleep(260);
      await page.screenshot({ path: join(shots, `${n}.png`) });
    },
    /** The same picture in the other theme. */
    dark: async (n) => {
      await page.emulateMedia({ colorScheme: "dark" });
      await a.shot(n);
      await page.emulateMedia({ colorScheme: "light" });
    },
    screen: (n) => page.evaluate((n) => window.terminalText(n), n),
    /** Asks the engine directly, for things a headless browser cannot do. */
    engine: (name, args = {}) => page.evaluate(([n, a]) => window.engine(n, a), [name, args]),
    /** Files let go over the window. */
    drop: (...paths) => a.engine("test_drop", { paths }),
    /** The same, over one element of the page. */
    dropOn: async (el, ...paths) => {
      const b = await el.boundingBox();
      const at = { x: b.x + b.width / 2, y: b.y + b.height / 2 };
      await page.evaluate((p) => window.emit("dragging", p), at);
      await a.engine("test_drop", { paths, at });
    },
    type: async (t) => {
      await page.keyboard.type(t);
      await page.keyboard.press("Enter");
    },
    sees: (text, ms = 5000) => until(async () => (await a.screen()).includes(text), `terminal shows "${text}"`, ms, a),
    state: (t) => page.locator(".sessions .foot > span:first-child", { hasText: new RegExp(`^${t}`) }).waitFor(),
  };
  apps.set(name, a);
  return a;
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export async function until(f, what, ms = 8000, a) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await f()) return;
    await sleep(40);
  }
  throw new Error(`waited ${ms} ms for: ${what}${a ? `\n--- screen\n${(await a.screen()).trim().slice(-600)}` : ""}`);
}
export function same(got, want, what) {
  const [g, w] = [got, want].map((x) => JSON.stringify(x));
  if (g !== w) throw new Error(`${what}: got ${g}, expected ${w}`);
}
export const ok = (v, what) => {
  if (!v) throw new Error(what);
};
/** WebKit is what the Mac app runs in. BROWSER=chromium stands in for WebView2, which the Windows app uses. */
export const launch = () => {
  const name = process.env.BROWSER ?? "webkit";
  // Chromium measures the terminal's canvas by the real scale, not the one Playwright pretends.
  return engines[name].launch({ headless: true, args: name === "chromium" ? ["--force-device-scale-factor=2"] : [] });
};
