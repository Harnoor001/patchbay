// Pictures of every screen, in both themes, with believable data.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync, readFileSync } from "node:fs";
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

// A training run to wait for, on the server whose status is shown.
const inside = (command) => execFileSync("docker", ["exec", "-u", "tester", "patchbay-test-sshd", "sh", "-c", `export HOME=/home/tester; cd; ${command}`]);
inside(`printf '  4242       1  26100 98.5 python train.py --lr 0.1\n' > programs && echo 61 > disk`);
const homes = [await prepare(), await prepare()];
await Promise.all(
  ["light", "dark"].map(async (theme, i) => {
    const a = await app(browser, base, theme, { home: homes[i], theme });
    const { page } = a;
    const shot = (n) => a.shot(`${n}-${theme}`);
    await a.nav("Hosts");
    await a.name("DGX H100").click();
    await page.mouse.move(600, 740);
    await sleep(400);
    await shot("hosts");
    for (const n of ["University Lab Server", "Cloud Development Machine"]) {
      await a.nav("Hosts");
      await a.name(n).click();
      await a.button("Connect").click();
      await a.button("Trust and connect").waitFor();
      if (n === "University Lab Server") {
        await sleep(600);
        await shot("connecting");
      }
      await a.button("Trust and connect").click();
      await a.state("Connected");
    }
    await a.type("clear; PS1='\\[\\033[32m\\]tester@cloud\\[\\033[0m\\]:\\[\\033[34m\\]\\w\\[\\033[0m\\]$ '; clear");
    await sleep(200);
    await a.type("ls -la --color=always /etc | head -12; printf '\\033[33mwarning\\033[0m 2 updates waiting\\n\\033[31merror\\033[0m   disk quota 92%%\\n'");
    await a.sees("quota");
    await shot("sessions");
    await a.type("mkdir -p ~/thesis/{data,figures,runs} && cd ~/thesis && seq 90000 > runs.csv && seq 4000 > train.py && seq 900 > plot.py && seq 300 > README.md && seq 70 > environment.yml && clear");
    await sleep(600);
    await a.type("printf 'epoch 12  loss 0.0418  acc 0.9871\\nepoch 13  loss 0.0397  acc 0.9880\\n\\033[32mcheckpoint saved\\033[0m\\n'");
    await a.sees("checkpoint saved");
    await a.nav("Hosts");
    await sleep(400);
    await shot("hosts-live");
    await page.getByRole("tab", { name: /Cloud/ }).click();
    const foot = page.locator(".sessions .foot");
    await a.button("Files", foot).click();
    await page.locator(".file", { hasText: "thesis" }).dblclick();
    await page.locator(".file", { hasText: "train.py" }).click();
    await shot("files");
    await a.button("Files", foot).click();
    if (!process.argv.includes("--quick")) {
      await a.button("Status", foot).click();
      await page.locator(".server .history-line").waitFor({ timeout: 15000 });
      await sleep(9000);
      await shot("server");
      await a.button("Status", foot).click();
    }
    // Copying between this Mac and a server.
    const here = join(a.home, "Documents/thesis/figures");
    mkdirSync(join(here, "drafts"), { recursive: true });
    for (const [f, n] of [["accuracy.pdf", 184_000], ["loss-curves.pdf", 96_000], ["overview.svg", 41_000], ["samples.png", 2_300_000], ["table-1.csv", 3_100]]) writeFileSync(join(here, f), Buffer.alloc(n));
    await a.nav("Files");
    const [left, right] = [page.locator(".side").nth(0), page.locator(".side").nth(1)];
    const row = (side, n) => side.locator(".file", { hasText: n });
    await row(left, "Documents").waitFor();
    await shot("copying-start");
    for (const n of ["Documents", "thesis", "figures"]) await row(left, n).dblclick();
    await right.getByRole("button", { name: "Cloud Development Machine" }).click();
    await row(right, "thesis").dblclick();
    await row(right, "figures").waitFor();
    await row(left, "accuracy.pdf").click();
    await row(left, "samples.png").click({ modifiers: ["Shift"] });
    const [from, to] = [await row(left, "loss-curves").boundingBox(), await row(right, "figures").boundingBox()];
    await page.mouse.move(from.x + 60, from.y + 14);
    await page.mouse.down();
    await page.mouse.move(to.x + 150, to.y + 16, { steps: 8 });
    await shot("copying");
    await page.setViewportSize({ width: 820, height: 560 });
    await page.mouse.move(560, 230, { steps: 2 });
    await shot("copying-small");
    await page.keyboard.press("Escape");
    await page.mouse.up();
    await page.setViewportSize({ width: 1200, height: 780 });
    await right.locator(".side-head button").click();
    await shot("copying-menu");
    await page.keyboard.press("Escape");
    await page.evaluate(async () => {
      const { engine } = window;
      const { hosts } = await engine("snapshot");
      const id = (n) => hosts.find((h) => h.name === n).id;
      const port = (o) => engine("save_forward", { id: "", kind: "local", listenPort: 0, targetHost: "localhost", targetPort: 0, name: "", ...o });
      await port({ hostId: id("Cloud Development Machine"), name: "Notebook", listenPort: 18000 + Math.floor(Math.random() * 900), targetPort: 8099 });
      await port({ hostId: id("DGX H100"), name: "TensorBoard", listenPort: 6006, targetPort: 6006 });
      await port({ hostId: id("DGX H100"), name: "Results database", listenPort: 5432, targetHost: "10.20.0.30", targetPort: 5432 });
      for (const [name, command] of [["Disk space", "df -h / | tail -1"], ["Who is on", "who"], ["Free GPUs", "nvidia-smi --query-gpu=index,name,utilization.gpu --format=csv,noheader"]]) await engine("save_command", { id: "", name, command });
    });
    await sleep(2100);
    await page.evaluate(() => dispatchEvent(new Event("focus")));
    await a.nav("Ports");
    await a.name("Notebook").click();
    await a.button("Open port").click();
    await a.button("Close port").waitFor();
    await sleep(700);
    await shot("ports");
    await a.nav("Commands");
    await a.button("Run on hosts", page.locator(".panel")).click();
    for (const n of ["University Lab Server", "Cloud Development Machine"]) await page.getByRole("checkbox", { name: new RegExp(`^${n}`) }).check();
    await a.button("Run on 2 hosts").click();
    await page.getByText(/^Finished on 2 hosts/).waitFor();
    await page.locator(".result button").first().click();
    await shot("commands");
    await a.nav("Hosts");
    await a.name("DGX H100").click({ button: "right" });
    await shot("menu");
    await page.getByRole("menuitem", { name: "Edit" }).click();
    await sleep(400);
    await shot("sheet");
    await page.keyboard.press("Escape");
    await a.nav("Keys");
    await a.name("Lab H100").click();
    await shot("keys");
    await page.evaluate(async () => {
      const { engine } = window;
      const { hosts } = await engine("snapshot");
      const p = hosts.find((h) => h.name === "University Lab Server");
      const db = (o, password) => engine("save_database", { database: { id: "", hostId: p.id, host: "localhost", port: 0, username: "", database: "", authDatabase: "", tls: false, signIn: "password", runAs: "", container: "", hasSavedPassword: false, ...o }, password });
      await db({ name: "Results", kind: "postgres", username: "analyst", database: "results" }, "not a real one");
      await db({ name: "Experiments", kind: "mongodb", username: "researcher", database: "runs", container: "mongo" }, "not a real one");
      await db({ name: "Accounts", kind: "mysql", signIn: "system", runAs: "root" });
      await engine("save_host", { host: p, passwords: { [p.defaultProfileId]: "not a real one" }, sudo: {} });
    });
    await sleep(2100);
    await page.evaluate(() => dispatchEvent(new Event("focus")));
    await a.nav("Hosts");
    await a.name("University Lab Server").click();
    await page.locator(".panel").getByText("Experiments").waitFor();
    await page.mouse.move(600, 740);
    await sleep(400);
    await shot("databases");
    await a.nav("Access");
    await a.name("Cloud Development Machine").click();
    await a.button("Check who can get in", page.locator(".panel")).click();
    await page.locator(".panel").getByText(/keys? opens? tester/).waitFor();
    await page.mouse.move(600, 740);
    await sleep(500);
    await shot("access");
    await a.nav("Settings");
    await shot("settings");
    await a.name("Terminal").click();
    await shot("settings-terminal");
    await a.nav("Hosts");
    await page.keyboard.press("Meta+k");
    await page.keyboard.type("cloud");
    await sleep(250);
    await shot("palette");
    await page.keyboard.press("Escape");
    await page.setViewportSize({ width: 820, height: 560 });
    await a.nav("Hosts");
    await sleep(300);
    await shot("hosts-small");
  }),
);
inside("rm -f programs disk");
await browser.close();
await cleanup();
server.close();
