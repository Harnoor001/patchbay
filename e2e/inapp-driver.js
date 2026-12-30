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
const errors = [];
addEventListener("error", (e) => errors.push(e.message));
addEventListener("unhandledrejection", (e) => errors.push(String(e.reason?.message ?? e.reason)));
document.addEventListener("securitypolicyviolation", (e) => errors.push(`blocked ${e.violatedDirective} ${e.blockedURI.slice(0, 40)}`));

const done = [];
try {
  (await until("the host list", () => [...document.querySelectorAll(".bay-host")].find((h) => h.textContent.includes("dgx-h100")))).querySelector(".bay-open").click();
  (await until("the identity question", () => button("Trust and connect"))).click();
  await until("a connection", () => document.querySelector(".status-state.on"));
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
  done.push(document.fonts.check('13px "Commit Mono"') && document.fonts.check('13px "Archivo Variable"') ? "fonts" : "NO FONTS");
  button("Disconnect").click();
  await until("the reconnect button", () => [...document.querySelectorAll(".ended button")].find((b) => b.textContent.includes("Reconnect")));
  done.push("disconnected");
  document.querySelector(".ended button").click();
  await until("a second connection", () => document.querySelector(".status-state.on"));
  type("echo again-$((5*5))\r");
  await sees("again-25");
  done.push("reconnected");
  button("Split").click();
  (await until("the split menu", () => [...document.querySelectorAll("[role=menuitem]")].find((b) => b.textContent.includes("Split right")))).click();
  await until("a second terminal", () => document.querySelectorAll(".pane:not(.pane-off) .term").length === 2 && document.querySelector(".status-state.on"));
  done.push("split");
  button("Files").click();
  await until("the files", () => document.querySelector(".files-list .file, .files-none"));
  button("Server").click();
  await until("the server's status", () => document.querySelector(".server [role=meter]"));
  done.push("files and server status");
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
