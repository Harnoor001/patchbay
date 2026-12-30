// Runs inside the real app window (see inapp.mjs). Clicks through a session and leaves the
// outcome in the data file, as the name of a workspace.
const rpc = (name, args) => window.__TAURI_INTERNALS__.invoke("rpc", { name, args });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (what, f) => {
  for (let i = 0; i < 200; i++) {
    const v = f();
    if (v) return v;
    await sleep(50);
  }
  throw new Error(`waited too long for ${what}`);
};
const button = (text) => [...document.querySelectorAll("button")].find((b) => b.offsetParent && b.textContent.trim() === text);
const type = (data) => document.querySelector(".pane:not(.pane-off) textarea").dispatchEvent(new InputEvent("input", { data, inputType: "insertText" }));
const sees = (t) => until(`"${t}" in the terminal`, () => window.terminalText().includes(t));
const foot = (text) => [...document.querySelectorAll(".sessions .foot button")].find((b) => b.offsetParent && b.textContent.trim() === text);
const connected = () => document.querySelector(".sessions .foot > span")?.textContent.startsWith("Connected");
const nav = (text) => [...document.querySelectorAll(".bar nav button")].find((b) => b.textContent.trim() === text).click();
const rows = (side) => [...document.querySelectorAll(`.side:nth-child(${side}) .file`)];
const row = (side, name) => rows(side).find((r) => r.querySelector(".file-name").textContent.trim() === name);
/** Drags one element onto another, with the events a mouse makes. */
const drag = async (from, to) => {
  const middle = (e) => { const r = e.getBoundingClientRect(); return { clientX: r.x + r.width / 2, clientY: r.y + r.height / 2, bubbles: true, button: 0 }; };
  const [a, b] = [middle(from), middle(to)];
  from.dispatchEvent(new PointerEvent("pointerdown", a));
  window.dispatchEvent(new PointerEvent("pointermove", { ...a, clientX: a.clientX + 12 }));
  await sleep(60);
  window.dispatchEvent(new PointerEvent("pointermove", b));
  await sleep(60);
  window.dispatchEvent(new PointerEvent("pointerup", b));
};
const errors = [];
addEventListener("error", (e) => errors.push(e.message));
addEventListener("unhandledrejection", (e) => errors.push(String(e.reason?.message ?? e.reason)));
document.addEventListener("securitypolicyviolation", (e) => errors.push(`blocked ${e.violatedDirective} ${e.blockedURI.slice(0, 40)}`));

const done = [];
try {
  (await until("the host list", () => [...document.querySelectorAll(".name")].find((h) => h.textContent.includes("dgx-h100")))).click();
  (await until("the host's panel", () => button("Connect"))).click();
  (await until("the identity question", () => button("Trust and connect"))).click();
  await until("a connection", connected);
  done.push("connected");
  type("echo typed-$((40+2))\r");
  await sees("typed-42");
  done.push("typing");
  const t0 = performance.now();
  type("head -c 6000000 /dev/zero | tr '\\0' x | fold -w 100; echo flood-$((1+1))\r");
  await sees("flood-2");
  done.push(`6 MB of output in ${Math.round(performance.now() - t0)} ms`);
  const canvas = document.querySelector(".pane:not(.pane-off) canvas");
  done.push(canvas ? "GPU drawing" : "plain drawing");
  await document.fonts.ready;
  done.push(document.fonts.check('13px "Commit Mono"') && document.fonts.check('13px "Mona Sans Variable"') ? "fonts" : "NO FONTS");
  foot("Disconnect").click();
  await until("the reconnect button", () => [...document.querySelectorAll(".ended button")].find((b) => b.textContent.includes("Reconnect")));
  done.push("disconnected");
  document.querySelector(".ended button").click();
  await until("a second connection", connected);
  type("echo again-$((5*5))\r");
  await sees("again-25");
  done.push("reconnected");
  foot("Split").click();
  (await until("the split menu", () => [...document.querySelectorAll("[role=menuitem]")].find((b) => b.textContent.includes("Split right")))).click();
  await until("a second terminal", () => document.querySelectorAll(".pane:not(.pane-off) .term").length === 2 && connected());
  done.push("split");
  foot("Files").click();
  await until("the files", () => document.querySelector(".files-list .file, .files-none"));
  foot("Status").click();
  await until("the server's status", () => document.querySelector(".server [role=meter]"));
  done.push("files and server status");
  nav("Files");
  (await until("this Mac's files", () => row(1, "to-copy"))).dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  await until("the folder", () => row(1, "patchbay-test-file.txt"));
  (await until("the hosts to choose from", () => [...document.querySelectorAll(".places button")].find((b) => b.textContent.includes("dgx-h100")))).click();
  await until("the server's files", () => document.querySelector(".side:nth-child(2) .files-list") && document.querySelector(".side:nth-child(2) .crumbs button"));
  await drag(row(1, "patchbay-test-file.txt"), document.querySelector(".side:nth-child(2) .files-list"));
  await until("the copy", () => row(2, "patchbay-test-file.txt") || button("Replace"));
  button("Replace")?.click();
  await until("the copy", () => [...document.querySelectorAll(".transfers small")].some((x) => /^In .* on dgx-h100/.test(x.textContent)));
  done.push("dragged a file to the server");
  row(1, "patchbay-test-file.txt").click();
  document.querySelector(".side:nth-child(1) .files-list").dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", metaKey: true, bubbles: true }));
  await until("the file to leave for the Bin", () => !row(1, "patchbay-test-file.txt"));
  done.push("moved a file to the Bin");
  const s = await rpc("snapshot", {});
  done.push(s.canTouchId ? "can ask the owner" : "NO way to ask the owner");
  done.push(`newer version on GitHub: ${(await rpc("check_updates", {}))?.version ?? "none"}`);
  const terminals = (await rpc("snapshot", {})).terminals.map((t) => t.name);
  done.push(`terminals found: ${terminals.join(" ")}`);
} catch (e) {
  done.push(`FAILED ${e.message}`);
}
if (errors.length) done.push(`ERRORS ${errors.join(" / ")}`);
for (const [i, d] of done.entries()) await rpc("save_workspace", { id: "", name: `${i + 1} ${d}`.slice(0, 60) }).catch(() => {});
await rpc("save_workspace", { id: "", name: "finished" });
