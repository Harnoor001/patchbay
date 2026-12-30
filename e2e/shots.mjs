// Pictures of every screen, in both themes, with believable data.
import { writeFileSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { app, build, cleanup, launch, scratch, serve, sleep } from "./harness.mjs";

if (!process.argv.includes("--no-build")) build();
const server = await serve();
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await launch();
const DAY = 86_400_000;

async function prepare() {
  const home = scratch({ config: null, keys: ["id_ed25519", "locked_ed25519", "team_rsa", "lab_ecdsa", "old_pem"] });
  const a = await app(browser, base, "prepare", { home });
  await a.page.evaluate(async () => {
    const { engine } = window;
    const s = await engine("snapshot");
    const id = (f) => s.keys.find((k) => k.fileName === f).id;
    const names = [["id_ed25519", "MacBook", "This computer\u2019s everyday key", 0], ["locked_ed25519", "Lab H100", "Research GPU servers", 1], ["team_rsa", "Team", "Shared by the lab", 2], ["lab_ecdsa", "Cloud", "Development machines", 5], ["old_pem", "Old laptop", "Kept until March", 4]];
    for (const [f, name, description, cord] of names) await engine("edit_key", { id: id(f), name, description, cord });
    const w = {};
    for (const n of ["Research", "Personal"]) w[n] = (await engine("save_workspace", { id: "", name: n })).id;
    const profile = (o) => ({ id: crypto.randomUUID(), name: "Direct", hostname: "", port: 22, username: "researcher", auth: "key", keyId: null, jumps: [], hasSavedPassword: false, advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm-256color", startupCommand: "", env: [] }, ...o });
    const add = (o, ...ps) => {
      const profiles = ps.map(profile);
      return engine("save_host", { host: { id: "", name: "", description: "", notes: "", tags: [], workspaceId: null, pinned: false, profiles, defaultProfileId: profiles[0].id, createdAt: 0, updatedAt: 0, lastConnectedAt: null, lastResult: null, configOrigin: null, ...o }, passwords: {} });
    };
    const lab = await add({ name: "University Lab Server", description: "Shared storage and builds", tags: ["lab"], workspaceId: w.Research }, { hostname: "127.0.0.1", port: 2206, username: "tester", keyId: id("team_rsa") });
    await add({ name: "DGX H100", description: "Research server", tags: ["gpu", "slurm"], workspaceId: w.Research, pinned: true, notes: "Long jobs go through Slurm." }, { hostname: "dgx-h100.example.edu", keyId: id("locked_ed25519") }, { name: "Through the lab", hostname: "10.20.0.11", keyId: id("locked_ed25519"), jumps: [{ kind: "host", hostId: lab.id, profileId: null }] });
    await add({ name: "DGX B200", description: "GPU compute", tags: ["gpu"], workspaceId: w.Research }, { hostname: "10.20.0.12", keyId: id("locked_ed25519"), jumps: [{ kind: "host", hostId: lab.id, profileId: null }] });
    await add({ name: "Personal VPS", description: "Blog and backups", tags: ["web"], workspaceId: w.Personal }, { hostname: "vps.example.net", username: "root", port: 2222, keyId: id("id_ed25519") });
    await add({ name: "Cloud Development Machine", description: "Ubuntu, 16 cores", tags: ["dev"], workspaceId: w.Personal }, { hostname: "127.0.0.1", port: 2201, username: "tester", keyId: id("lab_ecdsa") });
    await add({ name: "Department web server", description: "Course pages", tags: ["web"], workspaceId: w.Research }, { hostname: "cs.example.edu", username: "deploy", auth: "password" });
  });
  await a.page.context().close();
  a.stop();
  const file = join(home, "data/patchbay.json");
  const db = JSON.parse(readFileSync(file, "utf8"));
  const now = Date.now();
  const used = { "DGX H100": 0.02, "DGX B200": 0.9, "Personal VPS": 3, "University Lab Server": 1.2, "Department web server": 40 };
  db.history = [];
  for (const h of db.hosts) {
    if (!(h.name in used)) continue;
    const at = Math.round(now - used[h.name] * DAY);
    const bad = h.name === "Department web server";
    Object.assign(h, { lastConnectedAt: bad ? null : at, lastResult: { at, ok: !bad, message: bad ? "cs.example.edu did not answer within 15 seconds." : null } });
    db.history.push({ id: h.id, hostId: h.id, profileId: h.defaultProfileId, keyId: h.profiles[0].keyId, startedAt: at, endedAt: at + (bad ? 15_000 : 5_400_000), ok: !bad, message: bad ? "cs.example.edu did not answer within 15 seconds." : null, openedIn: null });
  }
  db.history.sort((x, y) => y.startedAt - x.startedAt);
  writeFileSync(file, JSON.stringify(db));
  return home;
}

const homes = [await prepare(), await prepare()];
await Promise.all(
  ["light", "dark"].map(async (theme, i) => {
    const a = await app(browser, base, theme, { home: homes[i], theme });
    const { page } = a;
    const shot = (n) => a.shot(`${n}-${theme}`);
    for (const n of ["University Lab Server", "Cloud Development Machine"]) {
      await a.nav("Hosts");
      await a.button(`Connect to ${n}`).click();
      await a.button("Trust and connect").click();
      await a.state("Connected");
    }
    await a.type("clear; PS1='\\[\\033[32m\\]tester@cloud\\[\\033[0m\\]:\\[\\033[34m\\]\\w\\[\\033[0m\\]$ '; clear");
    await sleep(200);
    await a.type("ls -la --color=always /etc | head -12; printf '\\033[33mwarning\\033[0m 2 updates waiting\\n\\033[31merror\\033[0m   disk quota 92%%\\n'");
    await a.sees("quota");
    await shot("sessions");
    await a.nav("Overview");
    await page.mouse.move(700, 700);
    await shot("overview");
    await a.nav("Hosts");
    await shot("hosts");
    await a.button("More for DGX H100").click();
    await shot("menu");
    await page.keyboard.press("Escape");
    await a.button("Edit DGX B200").click();
    await shot("sheet");
    await page.keyboard.press("Escape");
    await a.nav("SSH keys");
    await page.locator(".key-list button", { hasText: "Lab H100" }).click();
    await page.locator(".key-detail").evaluate((e) => e.scrollTo(0, 260));
    await shot("keys");
    await a.nav("Settings");
    await shot("settings");
    await page.setViewportSize({ width: 820, height: 560 });
    await a.nav("Hosts");
    await shot("hosts-small");
    await a.nav("Overview");
    await shot("overview-small");
  }),
);
await browser.close();
await cleanup();
server.close();
