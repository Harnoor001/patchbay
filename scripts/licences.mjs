// Collects the licence of every library that ends up in the app into src-tauri/licences.txt,
// which is packed into it. Their authors ask for that. Run by scripts/release.sh, and by `npm run release:windows`.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const cargo = (...args) => execFileSync("cargo", args, { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });

/** The licence files in a folder, as one text. */
const texts = (dir) =>
  readdirSync(dir).filter((f) => /^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(f) && !/\.(rs|js|html)$/.test(f)).sort()
    .flatMap((f) => { try { return [readFileSync(join(dir, f), "utf8").trim()]; } catch { return []; } }).join("\n\n");

const found = [];
const inApp = new Set(cargo("tree", "-p", "patchbay", "-e", "normal", "--prefix", "none", "--format", "{p}").split("\n").map((l) => l.split(" ").slice(0, 2).join(" ")).filter(Boolean));
for (const p of JSON.parse(cargo("metadata", "--format-version", "1")).packages) {
  if (p.source && inApp.has(`${p.name} v${p.version}`)) found.push({ name: `${p.name} ${p.version}`, licence: p.license ?? "see below", by: p.authors.join(", "), text: texts(dirname(p.manifest_path)) });
}
const seen = new Set();
const npm = (name, from) => {
  let dir = from;
  while (!existsSync(join(dir, "node_modules", name, "package.json"))) {
    if (dir === dirname(dir)) return;
    dir = dirname(dir);
  }
  dir = join(dir, "node_modules", name);
  if (seen.has(dir)) return;
  seen.add(dir);
  const p = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  const by = typeof p.author === "string" ? p.author : (p.author?.name ?? "");
  found.push({ name: `${p.name} ${p.version}`, licence: p.license ?? "see below", by, text: texts(dir) });
  for (const d of Object.keys(p.dependencies ?? {})) npm(d, dir);
};
for (const d of Object.keys(JSON.parse(readFileSync(join(root, "package.json"), "utf8")).dependencies)) npm(d, root);

// Many share a text word for word, so each text appears once, under everything it covers.
const groups = new Map();
for (const f of found) groups.set(f.text, [...(groups.get(f.text) ?? []), f]);
const parts = [...groups].map(([text, list]) => `${list.map((f) => `${f.name} (${f.licence})${!text && f.by ? `, by ${f.by}` : ""}`).join("\n")}\n\n${text || "No licence text comes with these. The names of their licences are above."}`);
const line = `\n\n${"=".repeat(78)}\n\n`;
writeFileSync(join(root, "src-tauri/licences.txt"), [readFileSync(join(root, "THIRD-PARTY.md"), "utf8").trim(), ...parts].join(line) + "\n");
console.log(`${found.length} libraries, ${groups.size} different texts, ${found.filter((f) => !f.text).length} without one`);
