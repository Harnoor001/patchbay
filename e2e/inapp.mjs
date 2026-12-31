// Builds the real app around the real interface plus a small driver, runs it with a scratch
// home folder, and reads the outcome from its data file. A window appears for a few seconds.
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { root, scratch, sleep } from "./harness.mjs";

const ui = join(root, "e2e/.run/inapp");
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: ["ignore", "ignore", "inherit"] });
run("npx", ["vite", "build", "--mode", "inapp", "--outDir", ui, "--emptyOutDir", "--logLevel", "error"]);
copyFileSync(join(root, "e2e/inapp-driver.js"), join(ui, "driver.js"));
const page = join(ui, "index.html");
writeFileSync(page, readFileSync(page, "utf8").replace("</body>", '<script type="module" src="/driver.js"></script></body>'));
const config = JSON.stringify({ identifier: "app.patchbay.test", build: { frontendDist: ui, beforeBuildCommand: "" } });
run("npx", ["tauri", "build", "--debug", "--no-bundle", "--config", config]);

const home = scratch();
mkdirSync(join(home, "to-copy"));
writeFileSync(join(home, "to-copy/patchbay-test-file.txt"), "from the in-app test\n");
const app = spawn(join(root, "target/debug/patchbay"), [], { env: { ...process.env, HOME: home }, stdio: ["ignore", "ignore", "inherit"] });
const file = join(home, "Library/Application Support/app.patchbay.test/patchbay.json");
let names = [];
for (let i = 0; i < 300 && !names.includes("finished"); i++) {
  await sleep(200);
  if (existsSync(file)) names = JSON.parse(readFileSync(file, "utf8")).workspaces.map((w) => w.name);
}
app.kill();
rmSync(home, { recursive: true, force: true });
console.log(names.join("\n") || "the app never reported back");
process.exit(names.includes("finished") && !names.some((n) => /FAILED|ERRORS|NO FONTS/.test(n)) ? 0 : 1);
