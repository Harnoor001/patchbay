import { readFileSync, writeFileSync, copyFileSync, chmodSync, statSync } from "node:fs";
import { execFileSync, spawn } from "node:child_process";
import { connect } from "node:net";
import { join } from "node:path";
import { CONFIG, PASSPHRASE, PASSWORD, app, apps, build, cleanup, launch, ok, root, same, scratch, serve, shots, sleep, until } from "./harness.mjs";

const only = process.argv.slice(2);
execFileSync("cargo", ["build", "-q", "-p", "patchbay-bridge"], { cwd: root, stdio: "inherit" });
build();
const server = await serve();
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await launch();
const results = [];

/** The first thing a server says on a port of this computer. */
const greeting = (port) =>
  new Promise((done) => {
    const c = connect(port, "127.0.0.1");
    const end = (said) => (c.destroy(), done(said));
    c.setTimeout(1500, () => end("")).on("error", () => end("")).once("data", (d) => end(d.toString("latin1")));
  });
const trust = (a) => a.button("Trust and connect").click();
/** Chooses a host, and presses the button that says Connect, or Show when it is connected. */
const openHost = async (a, name) => {
  await a.nav("Hosts");
  if ((await a.name(name).getAttribute("aria-selected")) !== "true") await a.name(name).click();
  await a.page.locator(".panel .btn-primary").first().click();
};
const fromMenu = async (a, name, item) => {
  await a.name(name).click({ button: "right" });
  await a.page.getByRole("menuitem", { name: item, exact: typeof item === "string" }).click();
};
const editHost = async (a, name) => {
  await a.nav("Hosts");
  await fromMenu(a, name, /^Edit/);
};
const settings = async (a, page) => {
  await a.nav("Settings");
  await a.name(page).click();
};
const tab = (a, name) => a.page.getByRole("tab", { name: new RegExp(name) });

/** Runs in the page: words with less than 4.5:1 against what is behind them, 3:1 when large, and cursors with less than 3:1. */
const contrasts = () => {
  const c = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true });
  const rgba = (v) => {
    c.clearRect(0, 0, 1, 1);
    c.fillStyle = v;
    c.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = c.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3]));
  const light = (x) => {
    const [r, g, b] = x.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const ratio = (a, b) => {
    const [x, y] = [light(a), light(b)].sort((p, q) => q - p);
    return (x + 0.05) / (y + 0.05);
  };
  const behind = (e) => {
    const layers = [];
    for (let x = e; x; x = x.parentElement) layers.unshift(rgba(getComputedStyle(x).backgroundColor));
    return layers.reduce((under, top) => over(top, under), [255, 255, 255]);
  };
  const out = [];
  for (const e of document.querySelectorAll("body *")) {
    if (e.closest(".xterm, .toasts, svg, .sample, :disabled") || !e.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
    if (![...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim())) continue;
    const s = getComputedStyle(e);
    const under = behind(e);
    const got = ratio(over(rgba(s.color), under), under);
    const size = Number.parseFloat(s.fontSize);
    const least = size >= 24 || (size >= 18.6 && s.fontWeight >= 660) ? 3 : 4.5;
    if (got < least) out.push(`"${e.textContent.trim().slice(0, 24)}" ${got.toFixed(2)}`);
  }
  for (const e of document.querySelectorAll(".cursor")) {
    const colour = getComputedStyle(e, "::before").backgroundColor;
    const got = ratio(rgba(colour), behind(e.parentElement));
    if (got < 3) out.push(`cursor ${colour} ${got.toFixed(2)}`);
  }
  return out;
};

const scenarios = {
  async keys(step) {
    const a = await app(browser, base, "keys");
    const { page } = a;
    await step("first run finds keys and imports ~/.ssh/config", async () => {
      await page.getByText("Found 7 keys on this computer and brought in 4 hosts").waitFor();
      same(await page.locator(".name").count(), 4, "hosts");
      same(await a.name("dgx-h100").innerText(), "dgx-h100\nid_ed25519\ntester@127.0.0.1:2201", "each host says which key opens it, and where it is");
      await a.shot("hosts-first-run");
    });
    await step("choosing a key for a host gives it that key, and Undo puts the old one back", async () => {
      await a.name("dgx-h100").click();
      const key = () => a.db().hosts.find((h) => h.name === "dgx-h100").profiles[0].keyId;
      const before = key();
      await a.button("Sign-in for dgx-h100").click();
      await page.getByRole("menuitemradio", { name: "lab_ecdsa" }).click();
      await page.getByText("dgx-h100 now uses lab_ecdsa.").waitFor();
      await a.name(/^dgx-h100, lab_ecdsa/).waitFor();
      ok(key() !== before, "saved");
      await a.button("Undo").click();
      await until(() => key() === before, "undo saved");
    });
    await step("a key says which hosts it opens, and can be given to one from there", async () => {
      await a.nav("Keys");
      await a.name("lab_ecdsa").click();
      await a.button("Use lab_ecdsa for a host").click();
      await page.getByRole("menuitemradio", { name: "vault" }).click();
      await page.getByText("vault now uses lab_ecdsa.").waitFor();
      await a.name(/^lab_ecdsa, opens vault/).waitFor();
      await page.locator(".opens li", { hasText: "vault" }).getByText("tester@127.0.0.1:2201").waitFor();
      await a.button("Undo").click();
      await a.name(/^lab_ecdsa, Not used yet/).waitFor();
    });
    await step("a key shows its type, fingerprint and public half only", async () => {
      await a.name("team_rsa").click();
      await page.getByText("RSA 3072", { exact: true }).last().waitFor();
      const want = execFileSync("ssh-keygen", ["-lf", join(a.home, ".ssh/team_rsa.pub")], { encoding: "utf8" }).split(" ")[1];
      await page.getByText(want).waitFor();
      same((await page.getByLabel("Public key", { exact: true }).innerText()).trim(), a.file(".ssh/team_rsa.pub").trim(), "public key text");
      await a.shot("keys");
    });
    await step("copy, export and share give out the public key", async () => {
      const pub = a.file(".ssh/team_rsa.pub").trim();
      await a.button("Copy public key").click();
      await page.getByText("Copied").first().waitFor();
      same(a.file("clipboard").trim(), pub, "clipboard");
      await a.button("Export .pub file").click();
      await page.getByText(/^Saved .*\.pub\.$/).waitFor();
      same(a.file("exports/team_rsa.pub").trim(), pub, "exported file");
      await a.button("Share").click();
      await until(() => a.has("shared"), "share sheet");
      same(a.file("shared").trim(), pub, "shared text");
    });
    await step("a name and description are saved and used in the shared block", async () => {
      await a.name("team_rsa").click();
      await page.getByLabel("Key name").fill("Lab H100");
      await page.keyboard.press("Enter");
      await a.name("Lab H100").waitFor();
      await page.getByLabel("Description", { exact: true }).fill("Research GPU server");
      await page.keyboard.press("Enter");
      await page.getByText("With description").click();
      await page.locator(".public-text", { hasText: "Research GPU server" }).waitFor();
      await a.button("Copy public key").click();
      await until(() => a.file("clipboard").includes("Research GPU server"), "block copied");
      ok(a.file("clipboard").includes(a.file(".ssh/team_rsa.pub").trim()), "the block holds the key itself");
    });
    await step("removing a key keeps its files, and it can come back", async () => {
      await a.button("More for Lab H100").click();
      ok(await page.getByRole("menuitem", { name: /^Remove from Patchbay/ }).isDisabled(), "a key in use cannot be removed");
      await page.keyboard.press("Escape");
      await a.name("stranger").click();
      await a.button("More for stranger").click();
      await page.getByRole("menuitem", { name: /^Remove from Patchbay/ }).click();
      await page.getByText("The key files stay where they are").waitFor();
      await page.getByRole("dialog").getByRole("button", { name: "Remove from Patchbay" }).click();
      await a.name("stranger").waitFor({ state: "detached" });
      ok(a.has(".ssh/stranger") && a.has(".ssh/stranger.pub"), "files are still there");
      await settings(a, "Removed keys");
      await a.button("Bring back").click();
      await a.nav("Keys");
      await a.name("stranger").waitFor();
    });
    await step("generate a key with a passphrase", async () => {
      await a.button("Generate a key").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill("Cloud box");
      await d.getByLabel("Passphrase", { exact: true }).fill("a long secret");
      await d.getByLabel("Repeat passphrase").fill("different");
      await d.getByText("The two passphrases differ.").waitFor();
      ok(await d.getByRole("button", { name: "Generate key" }).isDisabled(), "cannot generate with a mismatch");
      await d.getByLabel("Repeat passphrase").fill("a long secret");
      await a.shot("keys-generate");
      await d.getByRole("button", { name: "Generate key" }).click();
      await page.getByText("Made Cloud box.").waitFor();
      same(statSync(join(a.home, ".ssh/cloud_box")).mode & 0o777, 0o600, "private key mode");
      const pub = execFileSync("ssh-keygen", ["-y", "-P", "a long secret", "-f", join(a.home, ".ssh/cloud_box")], { encoding: "utf8" });
      same(pub.split(" ").slice(0, 2), a.file(".ssh/cloud_box.pub").split(" ").slice(0, 2), "ssh-keygen agrees");
      await page.getByText("Protected by a passphrase, saved in Keychain").waitFor();
    });
    await step("generating never overwrites a file", async () => {
      const before = a.file(".ssh/cloud_box");
      await a.button("Generate a key").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill("Cloud box");
      await d.getByRole("button", { name: "Generate key" }).click();
      await d.getByRole("alert").waitFor();
      same(a.file(".ssh/cloud_box"), before, "existing key");
      await d.getByRole("button", { name: "Cancel" }).click();
    });
    await step("import a key from elsewhere", async () => {
      const away = join(a.home, "from-usb.pem");
      copyFileSync(join(root, "e2e/.run/ssh/old_pem"), away);
      const text = readFileSync(away, "utf8");
      execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", join(a.home, "usb")]);
      a.write("pick-this", join(a.home, "usb"));
      await a.button("Import a key").click();
      const d = page.getByRole("dialog", { name: "Import a private key" });
      await d.getByLabel("Name", { exact: true }).fill("From USB");
      await d.getByRole("button", { name: "Import key" }).click();
      await page.getByText("Imported From USB.").waitFor();
      ok(a.has(".ssh/usb") && a.has("usb"), "copied, original kept");
      // The same key again is recognised instead of added twice.
      a.write("pick-this", away);
      await a.button("Import a key").click();
      await page.getByText("That key is already here as old_pem.").waitFor();
      same(readFileSync(away, "utf8"), text, "the picked file");
    });
    await step("missing halves and loose permissions are pointed out and fixed", async () => {
      copyFileSync(join(a.home, ".ssh/lab_ecdsa.pub"), join(a.home, ".ssh/orphan.pub"));
      execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", join(a.home, ".ssh/loose")]);
      execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", join(a.home, ".ssh/gone")]);
      execFileSync("rm", [join(a.home, ".ssh/gone"), join(a.home, ".ssh/loose.pub")]);
      chmodSync(join(a.home, ".ssh/loose"), 0o644);
      await page.evaluate(() => new Promise((r) => setTimeout(r, 2100)));
      await page.evaluate(() => dispatchEvent(new Event("focus")));
      await a.name("gone").getByText("Public half only").waitFor();
      await a.name("loose").click();
      await page.getByText("Other accounts on this computer can read it").waitFor();
      await a.button("Make it private").click();
      await page.getByText("Only you can read it").waitFor();
      same(statSync(join(a.home, ".ssh/loose")).mode & 0o777, 0o600, "mode");
      await a.button("Create .pub file").click();
      await until(() => a.has(".ssh/loose.pub"), ".pub file");
    });
    return a;
  },

  async sessions(step) {
    const a = await app(browser, base, "sessions");
    const { page } = a;
    await step("click a host, check its fingerprint, and get a real shell", async () => {
      await openHost(a, "dgx-h100");
      await page.getByText("First time connecting to this server").waitFor();
      const shown = await page.locator(".prints code").innerText();
      const real = execFileSync("bash", ["-c", "ssh-keyscan -p 2201 127.0.0.1 2>/dev/null | ssh-keygen -lf -"], { encoding: "utf8" });
      ok(real.includes(shown), `fingerprint ${shown} is one of the server's own`);
      await a.shot("session-new-server");
      await trust(a);
      await a.state("Connected");
      await a.type("echo sum-$((40+2)); printf '\\303\\251\\344\\270\\226\\n'");
      await a.sees("sum-42\n\u00e9\u4e16");
      ok(a.file(".ssh/known_hosts").includes("[127.0.0.1]:2201"), "saved to known_hosts");
    });
    await step("the server follows the window size", async () => {
      await page.setViewportSize({ width: 900, height: 600 });
      await sleep(300);
      const size = async (n) => {
        await a.type(`echo size${n}=$(stty size | tr ' ' x)`);
        await until(async () => new RegExp(`size${n}=\\d+x\\d+`).test(await a.screen()), "the size", 5000, a);
        return (await a.screen()).match(new RegExp(`size${n}=(\\d+)x(\\d+)`)).slice(1).map(Number);
      };
      const small = await size(1);
      await page.setViewportSize({ width: 1200, height: 780 });
      await sleep(300);
      const large = await size(2);
      ok(large[0] > small[0] && large[1] > small[1], `${large} is larger than ${small}`);
    });
    await step("Ctrl-C, colours and fast typing arrive intact", async () => {
      await a.type("sleep 60");
      await sleep(200);
      await page.keyboard.press("Control+c");
      const line = "the_quick_brown_fox_jumps_over_the_lazy_dog_0123456789";
      await a.type(`printf '\\033[31m%s\\033[0m\\n' ${line}_done`);
      await a.sees(`\n${line}_done`);
    });
    await step("a second session with a passphrase, asked for again when wrong", async () => {
      await openHost(a, "vault");
      await page.getByText("Unlock the key locked_ed25519").waitFor();
      await page.getByLabel("Passphrase", { exact: true }).fill("wrong one");
      await a.button("Unlock").click();
      await page.locator(".prompt .bad").waitFor();
      await a.shot("session-passphrase");
      await page.getByLabel("Passphrase", { exact: true }).fill(PASSPHRASE);
      await page.getByText("Save in Keychain").click();
      await a.button("Unlock").click();
      await a.state("Connected");
      await a.type("echo in-vault-$((1+1))");
      await a.sees("in-vault-2");
    });
    await step("a third through a jump host, all open at once", async () => {
      await openHost(a, "inner");
      await trust(a); // The jump host's own key.
      await page.locator(".prompt", { hasText: "First time" }).waitFor();
      await a.shot("session-jump");
      await trust(a);
      await a.state("Connected");
      await a.type("echo $SSH_CONNECTION | cut -d' ' -f4");
      await a.sees("2299");
      same(await page.getByRole("tab").count(), 3, "tabs");
      await tab(a, "dgx-h100").click();
      await a.type("echo still-$((5*5))");
      await a.sees("still-25");
      ok(!(await a.screen()).includes("in-vault"), "sessions do not mix");
      await a.shot("session-terminal");
    });
    await step("clicking a connected host shows its session instead of opening another", async () => {
      await a.nav("Hosts");
      await a.name("vault").click();
      await a.button("Show").click();
      await a.sees("in-vault-2");
      same(await page.getByRole("tab").count(), 3, "tabs");
    });
    await step("find, clear and zoom", async () => {
      await page.keyboard.press("Meta+f");
      await page.getByLabel("Find in terminal").fill("in-vault");
      await page.getByText(/\d of \d/).waitFor();
      await page.keyboard.press("Escape");
      const size = a.db().settings.terminal.fontSize;
      await page.keyboard.press("Meta+=");
      await until(() => a.db().settings.terminal.fontSize === size + 1, "zoom saved");
      await page.keyboard.press("Meta+0");
    });
    await step("paste goes to the server and copy comes back", async () => {
      await page.locator(".pane:not(.pane-off) .term").click({ button: "right", position: { x: 300, y: 200 } });
      a.page.keyboard.press("Escape");
      await a.nav("Keys");
      await a.button("Copy public key").click();
      await until(() => a.has("clipboard"), "clipboard");
      const copied = a.file("clipboard").trim();
      await tab(a, "vault").click();
      await page.locator(".pane:not(.pane-off) .term").click({ button: "right", position: { x: 300, y: 200 } });
      await page.getByRole("menuitem", { name: /^Paste/ }).click();
      await until(async () => (await a.screen()).replace(/\n/g, "").includes(copied.slice(0, 60)), "pasted text", 8000, a);
      await page.keyboard.press("Control+c");
    });
    await step("disconnect, then reconnect with Enter and no questions", async () => {
      await a.button("Disconnect").click();
      await page.locator(".pane:not(.pane-off) .ended").getByText("Disconnected").waitFor();
      await a.shot("session-ended");
      await page.keyboard.press("Enter");
      await a.state("Connected");
      ok((await a.screen()).includes("in-vault-2"), "scrollback is kept");
      await a.type("printf '\\033[?1049hfull screen'; sleep 60");
      await a.sees("full screen");
      await a.button("Disconnect").click();
      await page.locator(".pane:not(.pane-off) .ended").getByText("Disconnected").waitFor();
      await page.keyboard.press("Enter");
      await a.state("Connected");
      ok((await a.screen()).includes("in-vault-2"), "scrollback is kept after a full-screen program");
      await a.type("echo back-$((6*7))");
      await a.sees("back-42");
    });
    await step("a shell that exits is reported, and a lost server too", async () => {
      await a.type("exit 3");
      await page.getByText("The shell ended with status 3").waitFor();
      await tab(a, "dgx-h100").click();
      await a.type("echo before-$((7*7))");
      await a.sees("before-49");
      await a.type("kill -9 $PPID");
      await page.locator(".pane:not(.pane-off) .ended").waitFor();
      ok((await a.screen()).includes("before-49"), "what was there stays readable");
      // Nobody touches anything: it comes back by itself.
      await a.state("Connected");
      await a.type("echo again-$((6*6))");
      await a.sees("again-36");
    });
    await step("closing a live session asks first", async () => {
      await page.keyboard.press("Meta+w");
      await page.getByRole("heading", { name: "Disconnect from dgx-h100?" }).waitFor();
      await a.button("Cancel").click();
      same(await page.getByRole("tab").count(), 3, "tabs");
      await page.keyboard.press("Meta+w");
      await page.getByRole("dialog").getByRole("button", { name: "Disconnect" }).click();
      await until(async () => (await page.getByRole("tab").count()) === 2, "tab closed");
    });
    await step("a host can open in iTerm instead, once or always", async () => {
      await a.nav("Hosts");
      await fromMenu(a, "lab", "Open in iTerm");
      await page.getByText("Opened lab in iTerm.").waitFor();
      ok(a.file("opened-in").startsWith("com.googlecode.iterm2 "), "iTerm was asked");
      await settings(a, "Opening a host");
      await page.getByText("Open it in Terminal").click();
      await openHost(a, "lab");
      await page.getByText("Opened lab in Terminal.").waitFor();
      ok(a.file("opened-in").startsWith("com.apple.Terminal "), "Terminal was asked");
    });
    return a;
  },

  async trust(step) {
    const home = scratch();
    const wrong = readFileSync(join(home, ".ssh/id_ed25519.pub"), "utf8").split(" ").slice(0, 2).join(" ");
    writeFileSync(join(home, ".ssh/known_hosts"), `[127.0.0.1]:2206 ${wrong}\n`, { mode: 0o600 });
    const a = await app(browser, base, "trust", { home, theme: "dark" });
    const { page } = a;
    await step("a changed server key stops the connection and defaults to Disconnect", async () => {
      await openHost(a, "lab");
      await page.getByText("This server is not the one you trusted before").waitFor();
      ok(await a.button("Replace the key and connect").isDisabled(), "replacing needs a decision");
      await a.shot("session-changed-key-dark");
      await page.keyboard.press("Enter");
      await page.getByText("Connection cancelled").or(page.locator(".failure")).first().waitFor();
      ok(a.file(".ssh/known_hosts").includes(wrong), "the old key is still trusted");
    });
    await step("replacing it takes an explicit confirmation", async () => {
      await a.button("Try again").click();
      await page.getByText("I have confirmed the new key").click();
      await a.button("Replace the key and connect").click();
      await a.state("Connected");
      ok(!a.file(".ssh/known_hosts").includes(wrong), "replaced");
    });
    await step("add a password host, testing it before saving", async () => {
      await a.nav("Hosts");
      await a.button("New host").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill("Personal VPS");
      await d.getByLabel("Address").fill("ssh tester@127.0.0.1 -p 2202");
      await d.getByLabel("Port", { exact: true }).focus();
      same(await d.getByLabel("Address").inputValue(), "127.0.0.1", "address from the command");
      same(await d.getByLabel("Port", { exact: true }).inputValue(), "2202", "port from the command");
      same(await d.getByLabel("Username").inputValue(), "tester", "username from the command");
      await d.getByText("Password", { exact: true }).first().click();
      await d.locator(".secret input").fill("not it");
      await d.getByRole("button", { name: "Test connection" }).click();
      await trust(a);
      await d.locator(".prompt .bad, .failure").first().waitFor();
      const again = d.locator(".prompt");
      if (await again.count()) await again.getByRole("button", { name: "Cancel" }).click();
      await d.locator(".profile .secret input").first().fill(PASSWORD);
      await d.getByRole("button", { name: "Test connection" }).click();
      await d.getByText("It works. Signed in with").waitFor();
      ok(!a.db().hosts.some((h) => h.name === "Personal VPS"), "testing does not save");
      await a.shot("host-sheet-dark");
      await d.getByRole("button", { name: "Save and connect" }).click();
      await a.state("Connected");
      await a.type("echo vps-$((3*3))");
      await a.sees("vps-9");
    });
    await step("a password host without a saved password asks every time", async () => {
      await editHost(a, "Personal VPS");
      const d = page.getByRole("dialog");
      await d.getByRole("button", { name: "Forget" }).click();
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await tab(a, "Personal VPS").click();
      await a.button("Disconnect").click();
      await a.button("Reconnect", page.locator(".pane:not(.pane-off)")).click();
      await page.locator(".prompt .secret input").fill(PASSWORD);
      await a.shot("session-password-dark");
      await page.keyboard.press("Enter");
      await a.state("Connected");
    });
    await step("problems are explained in words", async () => {
      await a.nav("Hosts");
      await a.button("New host").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Address").fill("127.0.0.1");
      await d.getByLabel("Port", { exact: true }).fill("2");
      await d.getByLabel("Username").fill("tester");
      await d.getByRole("button", { name: "Test connection" }).click();
      await d.locator(".failure h3").waitFor();
      ok((await d.locator(".failure").innerText()).length > 30, "the message says something useful");
      await d.getByLabel("Address").fill("-oProxyCommand=evil");
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await d.locator(".failure h3").waitFor();
      ok(!JSON.stringify(a.db()).includes("ProxyCommand"), "a hostile address is refused");
      await page.keyboard.press("Escape");
      await page.getByRole("dialog", { name: "Discard your changes?" }).getByRole("button", { name: "Discard changes" }).click();
      await d.waitFor({ state: "detached" });
    });
    return a;
  },

  async hosts(step) {
    const a = await app(browser, base, "hosts");
    const { page } = a;
    const names = () => page.locator(".name-word").allInnerTexts();
    await a.nav("Hosts");
    await step("workspaces, tags, notes and pinning", async () => {
      await fromMenu(a, "dgx-h100", /^New workspace/);
      await page.getByLabel("Workspace name").fill("Research");
      await a.button("Create").click();
      await page.getByRole("group", { name: "Research" }).locator(".name", { hasText: "dgx-h100" }).waitFor();
      await editHost(a, "dgx-h100");
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill("DGX H100");
      await d.getByLabel("Description").fill("Research server");
      await d.getByLabel("Tags").fill("gpu,");
      await d.getByLabel("Tags").fill("lab");
      await d.getByLabel("Notes").fill("Queue closes at 6 pm");
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await page.getByText("Saved DGX H100.").waitFor();
      const h = a.db().hosts.find((h) => h.name === "DGX H100");
      same([h.tags, h.notes, !!h.workspaceId], [["gpu", "lab"], "Queue closes at 6 pm", true], "saved host");
      await fromMenu(a, "vault", "Pin to the top");
      await until(async () => (await names()).at(1) === "vault", "first of its group");
    });
    await step("typing anywhere finds a host, and the arrow keys and Return do the rest", async () => {
      await page.keyboard.type("queue 6");
      await until(async () => (await names()).join() === "DGX H100", "one match by note");
      await page.keyboard.press("Escape");
      await until(async () => (await names()).length === 4, "all again");
      await page.keyboard.type("team_rsa");
      await until(async () => (await names()).join() === "lab", "one match by key");
      await page.keyboard.press("Meta+f");
      await page.keyboard.type("nothing like this");
      await page.getByText("No host matches").waitFor();
      await a.button("Clear search and filter").click();
      const chosen = () => page.locator('.name[aria-selected="true"] .name-word').innerText();
      await page.keyboard.press("Home");
      same(await chosen(), (await names())[0], "the first");
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("ArrowUp");
      same(await chosen(), (await names())[1], "the second");
      await page.keyboard.press("End");
      same(await chosen(), (await names()).at(-1), "the last");
    });
    await step("filter by tag, sign-in and status", async () => {
      await a.button("Filter").click();
      await page.getByRole("menuitemradio", { name: "gpu" }).click();
      await until(async () => (await names()).join() === "DGX H100", "one match by tag");
      await a.button("Filter: gpu").waitFor();
      await a.button("Clear").click();
      await a.button("Filter").click();
      await page.getByRole("menuitemradio", { name: "Password" }).click();
      await page.getByText("No host matches").waitFor();
      await a.button("Clear search and filter").click();
      await until(async () => (await names()).length === 4, "all again");
    });
    await step("change a host's key from the list", async () => {
      await a.name("inner").click();
      await a.button("Sign-in for inner").click();
      await page.getByRole("menuitemradio", { name: "team_rsa" }).click();
      await page.getByText("inner now uses team_rsa.").waitFor();
    });
    await step("two profiles on one host, each with its own way in", async () => {
      await editHost(a, "DGX H100");
      const d = page.getByRole("dialog");
      await d.getByRole("button", { name: "Add profile" }).click();
      await d.getByLabel("Profile name").fill("Through lab");
      await d.getByRole("button", { name: "Add a jump host" }).click();
      await page.getByRole("menuitem", { name: /^lab/ }).click();
      await d.getByLabel("Address").fill("127.0.0.1");
      await d.getByLabel("Port", { exact: true }).fill("2299");
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await until(() => a.db().hosts.find((h) => h.name === "DGX H100").profiles.length === 2, "two profiles saved");
      const h = a.db().hosts.find((h) => h.name === "DGX H100");
      same([h.profiles.length, h.profiles[0].jumps.length, h.profiles[1].jumps[0].kind], [2, 0, "host"], "profiles");
      await fromMenu(a, "DGX H100", "Through lab");
      await trust(a);
      await page.locator(".prompt", { hasText: "First time" }).waitFor();
      await trust(a);
      await a.state("Connected");
      await a.type("echo $SSH_CONNECTION | cut -d' ' -f4");
      await a.sees("2299");
      await a.nav("Hosts");
    });
    await step("duplicate and delete", async () => {
      await fromMenu(a, "lab", "Duplicate");
      await page.getByText(/^Added lab/).waitFor();
      await until(async () => (await names()).length === 5, "one more");
      const copy = (await names()).find((n) => /^lab.+/.test(n));
      ok(copy, "a name of its own");
      await a.name(copy).click();
      await a.button(`More for ${copy}`).click();
      await page.getByRole("menuitem", { name: /^Delete/ }).click();
      await a.button("Delete host").click();
      await until(async () => !(await names()).includes(copy), "deleted");
      same((await names()).length, 4, "hosts");
    });
    await step("reachability check", async () => {
      await a.button("Check reachability").click();
      await page.getByText(/Answers in .* ms/).first().waitFor();
    });
    await step("the command palette connects from the keyboard", async () => {
      await page.keyboard.press("Meta+k");
      await page.keyboard.type("lab");
      await a.shot("palette");
      await page.keyboard.press("Enter");
      await page.getByRole("tab", { name: "lab", exact: true }).waitFor();
      await a.state("Connected");
      await a.type("echo from-palette-$((2+2))");
      await a.sees("from-palette-4");
    });
    await step("new entries in ~/.ssh/config are noticed and imported on request", async () => {
      a.write(".ssh/config", `${CONFIG}\nHost newbox\n  HostName 10.9.8.7\n  User root\n`);
      await sleep(2100);
      await page.evaluate(() => dispatchEvent(new Event("focus")));
      await a.nav("Hosts");
      await page.getByText("1 entry in ~/.ssh/config is new or changed.").waitFor();
      await a.button("Review").click();
      await a.button("Import", page.locator(".config li", { hasText: "newbox" })).click();
      await page.getByText("Imported 1 entry.").waitFor();
      ok(a.db().hosts.some((h) => h.name === "newbox"), "imported");
    });
    await step("everything is still there after a restart of the interface", async () => {
      await settings(a, "Appearance");
      await page.getByText("Dark", { exact: true }).click();
      await until(() => a.db().settings.theme === "dark", "theme saved");
      await page.reload();
      await page.locator(".app").waitFor();
      same(await page.evaluate(() => document.documentElement.dataset.theme), "dark", "theme");
      await a.nav("Hosts");
      same((await names()).length, 5, "hosts");
    });
    return a;
  },

  async panes(step) {
    const a = await app(browser, base, "panes");
    const { page } = a;
    const pane = (n) => page.locator(".pane:not(.pane-off)").nth(n);
    await step("splitting opens a second terminal without asking anything", async () => {
      await openHost(a, "dgx-h100");
      await trust(a);
      await a.state("Connected");
      await a.type("echo left-$((1+0))");
      await a.sees("left-1");
      await page.keyboard.press("Meta+d");
      await until(async () => (await page.locator(".pane:not(.pane-off)").count()) === 2, "two panes");
      await a.state("Connected");
      await a.type("echo right-$((1+1))");
      await a.sees("right-2");
      ok(!(await a.screen(0)).includes("right-2"), "each pane has its own shell");
      same(await page.getByRole("tab").count(), 1, "tabs");
      // Both shells belong to one sign-in.
      await a.type("echo parent=$PPID.");
      await a.sees("parent=");
      await page.keyboard.press("Meta+[");
      await a.type("echo parent=$PPID.");
      await until(async () => /parent=\d+\./.test(await a.screen()), "the other parent");
      const parent = async (n) => (await a.screen(n)).match(/parent=(\d+)\./)[1];
      same(await parent(0), await parent(1), "the server process behind both");
    });
    await step("typing in all panes reaches every one, and stops when told", async () => {
      await page.keyboard.press("Meta+Shift+d");
      await a.state("Connected");
      await page.keyboard.press("Meta+Alt+KeyI");
      await page.getByText("Typing in all 3 terminals").waitFor();
      await a.type("echo all-$((40+4))");
      for (const n of [0, 1, 2]) await until(async () => (await a.screen(n)).includes("all-44"), `pane ${n} got it`, 5000, a);
      await a.shot("panes-type-in-all");
      await page.getByText("Typing in all 3 terminals").click();
      await pane(0).locator(".term").click();
      await a.type("echo one-$((40+5))");
      await a.sees("one-45");
      ok(!(await a.screen(2)).includes("one-45"), "the others did not");
    });
    await step("dragging the line between panes changes both sizes", async () => {
      const line = page.getByRole("separator").first();
      const width = async () => (await pane(0).boundingBox()).width;
      const before = await width();
      const b = await line.boundingBox();
      await page.mouse.move(b.x + b.width / 2, b.y + b.height / 4);
      await page.mouse.down();
      await page.mouse.move(b.x + 200, b.y + b.height / 4, { steps: 4 });
      await page.mouse.up();
      ok((await width()) > before + 120, "wider");
      await line.focus();
      await page.keyboard.press("ArrowLeft");
      await line.dblclick();
      await until(async () => Math.abs((await width()) - before) < 3, "shared evenly again");
    });
    await step("closing panes asks, and leaves the others running", async () => {
      await pane(2).locator(".term").click();
      await page.keyboard.press("Meta+w");
      await page.getByRole("dialog").getByRole("button", { name: "Disconnect" }).click();
      await until(async () => (await page.locator(".pane:not(.pane-off)").count()) === 2, "one pane fewer");
      await a.type("echo left-over-$((3*3))");
      await a.sees("left-over-9");
    });
    await step("when the connection drops, both panes come back", async () => {
      await a.type("kill -9 $PPID");
      await page.locator(".ended").first().waitFor();
      await until(async () => (await page.locator(".ended").count()) === 0, "both reconnected", 12000);
      for (const n of [0, 1]) {
        await pane(n).locator(".term").click();
        await a.type(`echo back${n}-$((5*5))`);
        await a.sees(`back${n}-25`);
      }
    });
    await step("a saved command is typed, not run", async () => {
      await a.button("Commands", page.locator(".sessions .foot")).click();
      await page.getByRole("menuitem", { name: /^Save a command/ }).click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Command").fill("echo saved-$((8*8))");
      await d.getByLabel("Name").fill("Sixty-four");
      await d.getByRole("button", { name: "Save" }).click();
      await d.waitFor({ state: "detached" });
      await a.button("Commands", page.locator(".sessions .foot")).click();
      await page.getByRole("menuitem", { name: "Sixty-four" }).click();
      await a.sees("echo saved-$((8*8))");
      await sleep(300);
      ok(!(await a.screen()).includes("saved-64"), "it waits for Return");
      await page.keyboard.press("Enter");
      await a.sees("saved-64");
    });
    await step("a terminal on this computer, agreed to in a system dialog", async () => {
      a.write("say-no", "");
      await page.keyboard.press("Meta+Shift+t");
      await page.getByText("Terminals on this computer are switched off.").waitFor();
      ok(a.file("asked").includes("Allow terminals on this Mac?"), "asked");
      execFileSync("rm", [join(a.home, "say-no")]);
      await a.button("Try again").click();
      await a.state("Open");
      await until(async () => (await a.screen()).trim(), "the shell's prompt", 25000); // Whatever the user's own shell does first.
      await a.type("echo here-$((9*9))");
      await a.sees("here-81");
      same(await page.locator(".sessions .foot").getByRole("button", { name: "Files" }).count(), 0, "no server tools for this one");
      await page.keyboard.press("Meta+w");
      await page.getByRole("dialog").getByRole("button", { name: "Close", exact: true }).last().click();
    });
    await step("tabs come back next time, and only the one on screen connects", async () => {
      await openHost(a, "lab");
      await trust(a);
      await a.state("Connected");
      await settings(a, "Terminal");
      await page.getByText("Bring back my tabs when Patchbay opens").click();
      await until(() => a.db().openTabs.length === 3, "tabs remembered");
      await page.reload();
      await page.getByRole("tab").first().waitFor();
      same(await page.getByRole("tab").count(), 3, "tabs");
      await a.state("Connected");
      same(await page.locator(".tab .cursor-live").count(), 1, "connected so far");
      await tab(a, "lab").click();
      await a.state("Connected");
    });
    return a;
  },

  async copying(step) {
    const a = await app(browser, base, "copying", { size: { width: 1280, height: 800 } });
    const { page } = a;
    const dir = `/tmp/ui-${Math.random().toString(36).slice(2, 10)}`;
    const [left, right] = [page.locator(".side").nth(0), page.locator(".side").nth(1)];
    const file = (side, n) => side.locator(".file", { has: page.locator(".file-name", { hasText: new RegExp(`^${n.replace(/[.()]/g, "\\$&")}`) }) });
    const names = (side) => side.locator(".file .file-name").allInnerTexts();
    const docker = (...c) => execFileSync("docker", ["exec", "patchbay-test-sshd", ...c], { encoding: "utf8" });
    const copied = (n, t) => page.locator(".transfers li", { hasText: n }).getByText(t).first().waitFor({ timeout: 15000 });
    const goTo = async (side, path) => {
      await side.locator(".crumbs button").last().click();
      await side.getByLabel(/^Folder on/).fill(path);
      await page.keyboard.press("Enter");
    };
    /** An entry of the open menu, with or without a tick. */
    const entry = (n) => page.getByRole("menuitem", { name: n }).or(page.getByRole("menuitemcheckbox", { name: n })).or(page.getByRole("menuitemradio", { name: n })).first();
    const change = async (side, item) => {
      await side.locator(".side-head button").click();
      await entry(item).click();
    };
    /** Presses on one thing, moves to another in small steps, and lets go there. */
    const drag = async (from, to, before = async () => {}) => {
      const [f, t] = [await from.boundingBox(), await to.boundingBox()];
      await page.mouse.move(f.x + 60, f.y + f.height / 2);
      await page.mouse.down();
      await page.mouse.move(f.x + 80, f.y + f.height / 2 + 4, { steps: 3 });
      await page.mouse.move(t.x + t.width / 2, t.y + t.height / 2, { steps: 8 });
      await before();
      await page.mouse.up();
    };
    const list = (side) => side.locator(".files-list");
    await step("this Mac is on the left, and every host is one click away on the right", async () => {
      docker("sh", "-c", `mkdir -p ${dir}/www/deep ${dir}/other && echo theirs > ${dir}/index.html && seq 300000 > ${dir}/big.log && chown -R tester: ${dir}`);
      execFileSync("mkdir", ["-p", join(a.home, "Desktop"), join(a.home, "Documents/site/img"), join(a.home, "Downloads")]);
      a.write("Documents/index.html", "mine\n");
      a.write("Documents/notes.txt", "notes\n");
      a.write("Documents/site/a.css", "a\n");
      a.write("Documents/site/img/b.svg", "b\n");
      await a.nav("Files");
      await file(left, "Documents").waitFor();
      ok((await left.locator(".side-head").innerText()).includes("This Mac"), "this Mac");
      await right.getByRole("button", { name: "dgx-h100" }).waitFor();
      same(await right.getByRole("button", { name: "This Mac" }).count(), 0, "this Mac twice");
      await a.shot("copying-start");
      await right.getByRole("button", { name: "dgx-h100" }).click();
      await trust(a);
      await list(right).waitFor();
      same(await page.getByRole("tab").count(), 0, "session tabs");
    });
    await step("drag a file from this Mac to a server", async () => {
      await file(left, "Documents").dblclick();
      await file(left, "notes.txt").waitFor();
      await goTo(right, dir);
      await file(right, "www").waitFor();
      await drag(file(left, "notes.txt"), list(right), async () => {
        await page.getByText(`Copy to ${dir.slice(5)} on dgx-h100`).waitFor();
        await a.shot("copying-drag");
      });
      await file(right, "notes.txt").waitFor();
      await copied("notes.txt", `In ${dir.slice(5)} on dgx-h100`);
      same(docker("cat", `${dir}/notes.txt`), "notes\n", "the file on the server");
      ok(a.has("Documents/notes.txt"), "the original stays");
    });
    await step("a whole folder, let go over another folder, goes into that one", async () => {
      await drag(file(left, "site"), file(right, "www"), () => page.getByText("Copy to www on dgx-h100").waitFor());
      await copied("site", "In www on dgx-h100");
      same(docker("sh", "-c", `cd ${dir}/www/site && find . -type f | sort`), "./a.css\n./img/b.svg\n", "the folder");
    });
    await step("drag several files from the server to this Mac", async () => {
      await file(right, "big.log").click();
      await file(right, "other").click({ modifiers: ["Meta"] });
      await drag(file(right, "big.log"), list(left), () => page.getByText("2 items").first().waitFor());
      await file(left, "big.log").waitFor();
      await file(left, "other").waitFor();
      ok(a.file("Documents/big.log") === Array.from({ length: 300000 }, (_, i) => i + 1).join("\n") + "\n", "the same bytes");
    });
    await step("Escape puts it back, and letting go elsewhere does nothing", async () => {
      const before = await names(right);
      const f = await file(left, "index.html").boundingBox();
      const t = await list(right).boundingBox();
      await page.mouse.move(f.x + 60, f.y + 10);
      await page.mouse.down();
      await page.mouse.move(t.x + 90, t.y + 90, { steps: 6 });
      await page.locator(".carried").waitFor();
      await page.keyboard.press("Escape");
      same(await page.locator(".carried, .files-over, .file-over").count(), 0, "nothing carried");
      await page.mouse.up();
      await drag(file(left, "index.html"), page.locator(".bar"));
      await sleep(300);
      same(await names(right), before, "the server's files");
      same(await page.getByRole("dialog").count(), 0, "questions");
    });
    await step("a name that is taken is asked about, with three ways on", async () => {
      const again = async (answer) => {
        await drag(file(left, "index.html"), list(right));
        await page.getByRole("heading", { name: /^index.html is already in/ }).waitFor();
        if (answer === "Skip") await a.shot("copying-clash");
        await a.button(answer).click();
        await page.getByRole("dialog").waitFor({ state: "detached" });
      };
      await again("Skip");
      await sleep(400);
      same(docker("cat", `${dir}/index.html`), "theirs\n", "skipped");
      await again("Keep both");
      await file(right, "index (2).html").waitFor();
      same(docker("cat", `${dir}/index.html`), "theirs\n", "kept");
      await again("Replace");
      await until(() => docker("cat", `${dir}/index.html`) === "mine\n", "replaced");
    });
    await step("a folder opens when something is held over it", async () => {
      const from = await file(left, "notes.txt").boundingBox();
      const over = await file(right, "www").boundingBox();
      await page.mouse.move(from.x + 60, from.y + 10);
      await page.mouse.down();
      await page.mouse.move(over.x + 60, over.y + 14, { steps: 6 });
      await file(right, "deep").waitFor();
      await page.getByText(/^Copy to (www|deep|site) on dgx-h100$/).waitFor();
      const l = await list(right).boundingBox();
      await page.mouse.move(l.x + l.width / 2, l.y + l.height - 60, { steps: 4 });
      await page.getByText("Copy to www on dgx-h100").waitFor();
      await page.mouse.up();
      await file(right, "notes.txt").waitFor();
      same(docker("cat", `${dir}/www/notes.txt`), "notes\n", "in the folder that opened");
    });
    await step("buttons and keys do the same", async () => {
      await file(left, "index.html").click();
      await a.button("Copy to dgx-h100", left).click();
      await file(right, "index.html").waitFor();
      await file(right, "a.css").waitFor({ state: "detached" });
      await file(right, "site").dblclick();
      await file(right, "a.css").click();
      await list(right).focus();
      await page.keyboard.press("Meta+ArrowLeft");
      await file(left, "a.css").waitFor();
    });
    await step("from one server straight to another", async () => {
      await change(left, "lab");
      await trust(a);
      await list(left).waitFor();
      await goTo(left, `${dir}/other`);
      await left.getByText("This folder is empty").waitFor();
      await goTo(right, dir);
      await drag(file(right, "big.log"), list(left), () => page.getByText("Copy to other on lab").waitFor());
      await file(left, "big.log").waitFor();
      await copied("big.log", "In other on lab");
      same(docker("sh", "-c", `cmp ${dir}/big.log ${dir}/other/big.log && echo same`), "same\n", "the copy");
      await a.shot("copying-servers");
    });
    await step("the files of another user, with that user's password", async () => {
      docker("sh", "-c", "mkdir -p /root/secret-plans && echo root > /root/only-root.txt");
      await change(right, /^As another user/);
      const d = page.getByRole("dialog");
      await d.getByLabel("User on dgx-h100").waitFor();
      same(await d.getByLabel("User on dgx-h100").inputValue(), "root", "suggested");
      await a.shot("copying-as");
      await a.button("Open files", d).click();
      await page.locator(".prompt-card input, .cover input[type=password]").first().fill("over the top");
      await page.keyboard.press("Enter");
      await file(right, "only-root.txt").waitFor();
      ok((await right.locator(".side-head").innerText()).includes("as root"), "says as whom");
      await drag(file(right, "only-root.txt"), list(left));
      await file(left, "only-root.txt").waitFor();
      await a.shot("copying-root");
    });
    await step("the way back to oneself is in the same menu, and the other user is remembered", async () => {
      await change(right, "tester");
      await until(async () => !(await right.locator(".side-head").innerText()).includes("as root"), "oneself again");
      await list(right).waitFor();
      await right.locator(".side-head button").click();
      await entry("as root").waitFor();
      await page.keyboard.press("Escape");
    });
    await step("sudo works with one's own password, and a wrong one says so", async () => {
      await change(right, /^As another user/);
      const d = page.getByRole("dialog");
      await d.getByRole("radio", { name: /may use sudo/ }).check();
      await a.button("Open files", d).click();
      const field = page.locator(".cover input[type=password]").first();
      await field.fill("not it");
      await page.keyboard.press("Enter");
      await page.locator(".cover").getByText(/wrong|not accepted|try again/i).first().waitFor();
      await field.fill(PASSWORD);
      await page.keyboard.press("Enter");
      await file(right, "only-root.txt").waitFor();
    });
    await step("a server without SFTP shows its files too", async () => {
      await change(right, /^Disconnect/);
      await right.getByRole("button", { name: "This Mac" }).waitFor();
      await a.engine("save_host", { host: { id: "", name: "old-box", description: "", notes: "", tags: [], workspaceId: null, pinned: false, profiles: [{ id: "p", name: "Direct", hostname: "127.0.0.1", port: 2211, username: "tester", auth: "key", keyId: (await a.engine("snapshot")).keys.find((k) => k.fileName === "id_ed25519").id, jumps: [], hasSavedPassword: false, users: [], advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm-256color", startupCommand: "", env: [] } }], defaultProfileId: "p", createdAt: 0, updatedAt: 0, lastConnectedAt: null, lastResult: null, configOrigin: null }, passwords: {} });
      await page.evaluate(() => dispatchEvent(new Event("focus")));
      await right.getByRole("button", { name: "old-box" }).click();
      await trust(a);
      await list(right).waitFor();
      await goTo(right, dir);
      await file(right, "index.html").waitFor();
      await drag(file(right, "index.html"), list(left));
      await file(left, "index.html").waitFor();
    });
    await step("deleting on this Mac goes to the Bin, and files from the Finder land where they are let go", async () => {
      await change(left, "This Mac");
      await file(left, "Documents").dblclick();
      await file(left, "notes.txt").click();
      await list(left).focus();
      await page.keyboard.press("Meta+Backspace");
      await page.getByText("Moved notes.txt to the Bin.").waitFor();
      await file(left, "notes.txt").waitFor({ state: "detached" });
      ok(a.has("Bin/notes.txt"), "in the Bin");
      a.write("finder.txt", "finder\n");
      await a.dropOn(file(right, "www"), join(a.home, "finder.txt"));
      await copied("finder.txt", "In www on old-box");
      same(docker("cat", `${dir}/www/finder.txt`), "finder\n", "in the folder under the pointer");
    });
    await step("private keys cannot be dragged to a server", async () => {
      await goTo(left, join(a.home, ".ssh"));
      const gone = a.button("Show", left);
      if (await gone.count()) await gone.click();
      await file(left, "id_ed25519").first().waitFor();
      await drag(file(left, "id_ed25519").first(), list(right));
      await page.getByText(/never sends private keys/).first().waitFor();
      same(docker("sh", "-c", `find ${dir} -name 'id_*' | wc -l`).trim(), "0", "keys on the server");
    });
    await step("Files in the panel of a host opens it beside this Mac", async () => {
      await a.nav("Hosts");
      await a.name("vault").click();
      await a.button("Files", page.locator(".panel")).click();
      ok((await right.locator(".side-head").innerText()).includes("vault"), "on the right");
      docker("sh", "-c", `rm -rf ${dir} /root/secret-plans /root/only-root.txt`);
    });
    return a;
  },

  async files(step) {
    const a = await app(browser, base, "files", { size: { width: 1280, height: 800 } });
    const { page } = a;
    const dir = `/tmp/ui-${Math.random().toString(36).slice(2, 10)}`;
    const file = (n) => page.locator(".file", { hasText: n });
    const files = page.locator(".files");
    /** Types in the terminal, which shares the tab with the files. */
    const inTerminal = async (t) => {
      await page.locator(".pane:not(.pane-off) .term").click();
      await a.type(t);
    };
    const copied = (n, t) => page.locator(".transfers li", { hasText: n }).getByText(t).waitFor();
    await step("files open beside the terminal without another sign-in", async () => {
      await openHost(a, "dgx-h100");
      await trust(a);
      await a.state("Connected");
      await a.type(`mkdir -p ${dir}/data/deep && cd ${dir} && echo one > notes.txt && echo theirs > report.txt && seq 200000 > big.log && touch .hidden && ln -s notes.txt link.txt && echo made-$((1+2))`);
      await a.sees("made-3");
      await a.button("Files", page.locator(".sessions .foot")).click();
      await files.waitFor();
      await a.button("tester", files).click();
      await page.getByLabel("Folder on the server").fill(dir);
      await page.keyboard.press("Enter");
      await file("big.log").waitFor();
      same(await page.locator(".file .file-name").allInnerTexts(), ["data", "big.log", "link.txt", "notes.txt", "report.txt"], "folders first, hidden ones hidden");
      await a.shot("files");
    });
    await step("sort, show hidden files, filter, and walk around with the keyboard", async () => {
      await a.button("Sort by size", files).click();
      same((await page.locator(".file .file-name").allInnerTexts())[1], "big.log", "largest first");
      await a.button("Sort by name", files).click();
      await a.button("Show 1 hidden file", files).click();
      await file(".hidden").waitFor();
      await a.button("Hide hidden files", files).click();
      await file("notes.txt").click();
      await page.keyboard.press("Meta+f");
      await page.getByLabel("Filter this folder").fill("rep");
      await until(async () => (await page.locator(".file").count()) === 1, "filtered");
      await page.keyboard.press("Escape");
      await file("data").dblclick();
      await file("deep").waitFor();
      await page.locator(".files-list").focus();
      await page.keyboard.press("Backspace");
      await page.locator(".file.on", { hasText: "data" }).waitFor();
      await page.keyboard.press("Enter");
      await file("deep").waitFor();
      await a.button("Up one folder", files).click();
      await file("big.log").waitFor();
    });
    await step("make a folder, rename, and go there in the terminal", async () => {
      await a.button("Upload, make a folder, and more", files).click();
      await page.getByRole("menuitem", { name: "New folder" }).click();
      await page.getByLabel("New folder name").fill("it's new");
      await page.keyboard.press("Enter");
      await page.locator(".file.on", { hasText: "it's new" }).waitFor();
      await page.keyboard.press("F2");
      await page.getByLabel(/^New name for/).fill("it's (renamed) $(x)");
      await page.keyboard.press("Enter");
      await file("renamed").click({ button: "right" });
      await page.getByRole("menuitem", { name: "Go there in the terminal" }).click();
      await page.keyboard.press("Enter");
      await a.type("pwd; echo there-$((2+2))");
      await a.sees(`${dir}/it's (renamed) $(x)\nthere-4`);
      await a.type("cd ..");
    });
    await step("upload, with a question before anything is replaced", async () => {
      a.write("report.txt", "mine\n");
      a.write("fresh.txt", "fresh\n");
      a.write("pick-files", ["report.txt", "fresh.txt"].map((f) => join(a.home, f)).join("\n"));
      const upload = async () => {
        await a.button("Upload, make a folder, and more", files).click();
        await page.getByRole("menuitem", { name: /^Upload files/ }).click();
      };
      await upload();
      await page.getByRole("heading", { name: `report.txt is already in ${dir.slice(5)}` }).waitFor();
      await a.shot("files-conflict");
      await a.button("Keep both").click();
      await file("report (2).txt").waitFor();
      await file("fresh.txt").waitFor();
      await inTerminal("cat report.txt 'report (2).txt'; echo read-$((1+1))");
      await a.sees("theirs\nmine\nread-2");
      a.write("pick-files", join(a.home, "report.txt"));
      await upload();
      await a.button("Replace").click();
      await copied("report.txt", `In ${dir.slice(5)} on dgx-h100, 5 bytes`);
      await inTerminal("cat report.txt; echo read-$((2+2))");
      await a.sees("mine\nread-4");
    });
    await step("files dropped on the window are uploaded to the folder on screen, and keys are refused", async () => {
      a.write("dropped.txt", "dropped\n");
      const b = await page.locator(".files-list").boundingBox();
      await page.evaluate((at) => window.emit("dragging", at), { x: b.x + 90, y: b.y + b.height - 30 });
      await page.getByText(`Copy to ${dir.slice(5)} on dgx-h100`).waitFor();
      await a.shot("files-drop");
      await a.drop(join(a.home, "dropped.txt"));
      await file("dropped.txt").waitFor();
      same(await page.locator(".carried, .files-over").count(), 0, "the target is gone");
      await a.drop(join(a.home, ".ssh/id_ed25519"));
      await page.getByText("Patchbay never sends private keys anywhere").waitFor();
      same(await page.locator(".file", { hasText: "id_ed25519" }).count(), 0, "keys on the server");
      same(await page.getByRole("dialog").count(), 0, "import dialogs");
    });
    await step("download, then show it in the Finder", async () => {
      await file("big.log").click();
      await a.button("Download", files).click();
      await copied("big.log", "In Downloads on this Mac");
      const want = Array.from({ length: 200000 }, (_, i) => i + 1).join("\n") + "\n";
      ok(a.file("Downloads/big.log") === want, "the same bytes");
      await a.button("Show in Finder", files).click();
      await until(() => a.has("revealed"), "revealed");
      ok(a.file("revealed").endsWith("/Downloads/big.log"), "the right file");
    });
    await step("edit a file here and it is saved there", async () => {
      await file("notes.txt").dblclick();
      await page.getByText("Opened notes.txt.").waitFor();
      const local = a.file("editing");
      writeFileSync(local, "changed here\n");
      await copied("notes.txt", "Saved to the server.");
      await inTerminal("cat notes.txt; echo read-$((3+3))");
      await a.sees("changed here\nread-6");
    });
    await step("delete asks first, and says there is no Bin", async () => {
      await file("dropped.txt").click();
      await file("fresh.txt").click({ modifiers: ["Meta"] });
      await page.locator(".files-list").focus();
      await page.keyboard.press("Meta+Backspace");
      await page.getByRole("heading", { name: "Delete 2 items?" }).waitFor();
      await page.getByText("There is no Bin").waitFor();
      await page.getByRole("dialog").getByRole("button", { name: "Delete" }).click();
      await file("fresh.txt").waitFor({ state: "detached" });
      same(await page.locator(".file", { hasText: "dropped" }).count(), 0, "deleted");
    });
    await step("a folder that may not be opened says so, and the old one stays", async () => {
      await page.getByRole("button", { name: dir.slice(5), exact: true }).click();
      await page.getByLabel("Folder on the server").fill("/root");
      await page.keyboard.press("Enter");
      await page.locator(".files-error").waitFor();
      ok((await page.locator(".files-error").innerText()).toLowerCase().includes("permission"), "says why");
      await file("big.log").waitFor();
      await a.button("Dismiss", files).click();
      await a.button("Files", page.locator(".sessions .foot")).click();
      await files.waitFor({ state: "detached" });
    });
    await step("server status and containers", async () => {
      await a.button("Status", page.locator(".sessions .foot")).click();
      const s = page.locator(".server");
      await s.getByRole("meter", { name: "Memory" }).first().waitFor();
      await s.getByRole("heading", { name: /GPU/ }).waitFor();
      await s.locator(".container").first().waitFor();
      await s.locator(".history-line").waitFor({ timeout: 12000 });
      await a.shot("server");
      await s.locator(".container").first().getByRole("button", { name: "Open shell" }).click();
      await a.state("Connected");
      same(await page.getByRole("tab").count(), 2, "tabs");
      await a.shot("container");
    });
    return a;
  },

  async ports(step) {
    const a = await app(browser, base, "ports", { theme: "dark" });
    const { page } = a;
    const mine = 21000 + Math.floor(Math.random() * 9000);
    const get = () => fetch(`http://127.0.0.1:${mine}/`).then((r) => r.text(), () => null);
    await step("a port is explained before it is made", async () => {
      await a.nav("Ports");
      await page.getByText("No ports yet").waitFor();
      await a.button("New port").first().click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Host").selectOption({ label: "dgx-h100" });
      await d.getByRole("button", { name: "Jupyter" }).click();
      await d.getByText("localhost:8888 on this Mac leads to port 8888 on dgx-h100.").waitFor();
      await d.getByLabel("Port on the server").fill("8099");
      same(await d.getByLabel("Port on this Mac").inputValue(), "8099", "the other end follows");
      await d.getByLabel("Port on this Mac").fill(String(mine));
      await d.getByLabel("Name").fill("Notebook");
      await a.shot("port-sheet-dark");
      await d.getByRole("button", { name: "Save and open" }).click();
    });
    await step("signing in happens on the page, then the port carries real traffic", async () => {
      await trust(a);
      await page.locator(".panel [role=status]", { hasText: /^Open$/ }).waitFor();
      ok((await get())?.includes("hello from the inside"), "the page from inside the server");
      await a.button("Open in browser").click();
      await until(() => a.has("opened-url"), "browser");
      same(a.file("opened-url").replace(/\/$/, ""), `http://localhost:${mine}`, "address");
      same(await page.getByRole("navigation", { name: "Main" }).locator(".cursor-live").count(), 1, "a mark beside Ports");
      await a.shot("ports-dark");
    });
    await step("it stays open while looking elsewhere, and closes when told", async () => {
      await a.nav("Hosts");
      ok(await get(), "still open");
      await a.nav("Ports");
      await a.button("Close port").click();
      await until(async () => (await get()) === null, "closed");
    });
    await step("a port that is already taken is said plainly", async () => {
      const { createServer } = await import("node:net");
      const s = createServer().listen(mine, "127.0.0.1");
      await a.button("Open port").click();
      await page.locator(".panel .failure h3").waitFor();
      s.close();
      await a.button("Open port").waitFor();
      await a.name(/^Notebook, Did not open/).waitFor();
    });
    await step("edit, copy and delete", async () => {
      await a.button("More for Notebook").click();
      await page.getByRole("menuitem", { name: /^Edit/ }).click();
      await page.getByRole("dialog").getByText("Proxy", { exact: true }).click();
      await page.getByText("SOCKS proxy localhost").waitFor();
      await a.button("Save").click();
      await page.getByText(/^Programs that use/).waitFor();
      await a.button("More for Notebook").click();
      await page.getByRole("menuitem", { name: /^Delete/ }).click();
      await a.button("Delete port").click();
      await page.getByText("No ports yet").waitFor();
      same(a.db().forwards, [], "saved ports");
    });
    return a;
  },

  async commands(step) {
    const a = await app(browser, base, "commands");
    const { page } = a;
    const result = (n) => page.locator(".result", { hasText: n });
    await step("save a command and run it on three hosts at once", async () => {
      await a.nav("Commands");
      await a.button("Save a command").first().click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Command").fill("echo on-$(whoami); printf '\\033[31mred\\033[0m\\n'; exit $(( $(id -u) > 0 ? 0 : 1 ))");
      await d.getByLabel("Name").fill("Who");
      await d.getByRole("button", { name: "Save" }).click();
      await a.button("Run on hosts", page.locator(".panel")).click();
      await page.getByRole("button", { name: "All hosts" }).click();
      await page.getByRole("checkbox", { name: /^inner/ }).uncheck();
      await a.shot("command-run");
      await a.button("Run on 3 hosts").click();
    });
    await step("each host asks for what it needs in its own row", async () => {
      await a.button("Trust and connect", result("lab")).click();
      const first = page.locator(".result").filter({ has: page.getByText("First time") }).first();
      while (await first.count()) {
        await a.button("Trust and connect", first).click();
        await sleep(300);
      }
      await result("vault").getByLabel("Passphrase", { exact: true }).fill(PASSPHRASE);
      await a.shot("command-asks");
      await a.button("Unlock", result("vault")).click();
      await page.getByText(/^Finished on 3 hosts/).waitFor();
      await result("lab").getByRole("button").first().click();
      await result("lab").locator("pre").waitFor();
      same(await result("lab").locator("pre").innerText(), "on-tester\nred\n", "output without colour codes");
      await a.shot("command-results");
    });
    await step("failures stand out", async () => {
      await a.button("Run on hosts").first().click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Command").fill("echo oops >&2; exit 3");
      await d.getByRole("checkbox", { name: /^dgx-h100/ }).check();
      await d.getByRole("button", { name: "Run on 1 host" }).click();
      await page.getByText("Ended with status 3").waitFor();
      await page.locator(".result-body pre", { hasText: "oops" }).waitFor();
      await a.button("Clear").click();
      await page.getByText("Ended with status 3").waitFor({ state: "detached" });
    });
    await step("a long one can be stopped", async () => {
      await a.button("Run on hosts").first().click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Command").fill("echo started; sleep 100");
      await d.getByRole("checkbox", { name: /^dgx-h100/ }).check();
      await d.getByRole("button", { name: "Run on 1 host" }).click();
      await page.locator(".result-body pre", { hasText: "started" }).waitFor();
      await a.button("Stop").click();
      await page.getByText("Stopped").waitFor();
    });
    return a;
  },

  async rotation(step) {
    const a = await app(browser, base, "rotation");
    const { page } = a;
    const generate = async (name) => {
      await a.nav("Keys");
      await a.button("Generate a key").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill(name);
      await d.getByRole("button", { name: "Generate key" }).click();
      await d.waitFor({ state: "detached" });
    };
    const keyOf = (host) => {
      const db = a.db();
      return db.keys.find((k) => k.id === db.hosts.find((h) => h.name === host).profiles[0].keyId).name;
    };
    const mine = Math.random().toString(36).slice(2, 7);
    await step("a new key is put on a server, proven, and used", async () => {
      await generate(`fresh ${mine}`);
      await a.button("Put on a server").click();
      await page.getByRole("menuitem", { name: "dgx-h100" }).click();
      await page.getByText("The private key stays on this computer.").waitFor();
      same(keyOf("dgx-h100"), "id_ed25519", "nothing has changed yet");
      await a.shot("key-install");
      await a.button("Put it there").click();
      await trust(a);
      await page.getByText(`fresh ${mine} is on dgx-h100, and is now used for it.`).waitFor();
      await until(() => keyOf("dgx-h100") === `fresh ${mine}`, "the host uses it");
      await openHost(a, "dgx-h100");
      await a.state("Connected");
      await a.type(`grep -c '${a.file(`.ssh/fresh_${mine}.pub`).split(" ")[1]}' .ssh/authorized_keys; echo counted-$((1+1))`);
      await a.sees("\n1\ncounted-2");
    });
    await step("replacing a key everywhere swaps it on the server and removes the old one", async () => {
      await generate(`second ${mine}`);
      await a.name(`fresh ${mine}`).click();
      await a.button(`More for fresh ${mine}`).click();
      await page.getByRole("menuitem", { name: /^Replace this key/ }).click();
      const d = page.getByRole("dialog");
      await d.getByLabel("New key").selectOption({ label: `second ${mine}` });
      await a.shot("key-replace");
      await d.getByRole("button", { name: "Replace" }).click();
      await d.getByText("Replaced").waitFor();
      await a.shot("key-replaced");
      await d.getByRole("button", { name: "Done" }).click();
      same(keyOf("dgx-h100"), `second ${mine}`, "the host's key");
      await tab(a, "dgx-h100").click();
      await a.type(`grep -c '${a.file(`.ssh/fresh_${mine}.pub`).split(" ")[1]}' .ssh/authorized_keys; echo gone-$((1+1))`);
      await a.sees("\n0\ngone-2");
      ok(a.has(`.ssh/fresh_${mine}`), "the old key file is still here");
      // Leave the shared test server as it was.
      await a.type(`grep -vF '${a.file(`.ssh/second_${mine}.pub`).split(" ")[1]}' .ssh/authorized_keys > .ssh/k-${mine} && mv .ssh/k-${mine} .ssh/authorized_keys; echo tidy-$((1+1))`);
      await a.sees("tidy-2");
    });
    await step("a server that refuses is left as it was", async () => {
      await a.nav("Hosts");
      await a.name("lab").click();
      await a.button("Sign-in for lab").click();
      await page.getByRole("menuitemradio", { name: "stranger" }).click();
      await page.getByText("lab now uses stranger.").waitFor();
      await fromMenu(a, "lab", /^Put a key on this server/);
      await page.getByRole("dialog").getByLabel("Key").selectOption({ label: `second ${mine}` });
      await a.button("Put it there").click();
      await trust(a);
      await page.locator(".dialog .failure h3").waitFor();
      same(keyOf("lab"), "stranger", "the host's key");
      await a.button("Cancel").click();
    });
    return a;
  },

  async windows(step) {
    const a = await app(browser, base, "windows", { system: "Win32" });
    const { page } = a;
    const term = page.locator(".pane:not(.pane-off) .term");
    // Keys typed before the program has stopped would be thrown away with it.
    const interrupt = async () => {
      await page.keyboard.press("Control+c");
      await until(async () => /\$$/.test((await a.screen()).trim()), "the prompt comes back", 5000, a);
    };
    await step("Windows gets its own words, not a Mac's", async () => {
      const words = async () => ok(!/Keychain|Finder|XQuartz|Touch ID|\bMac\b|[\u2318\u21e7\u2325]/.test(await page.locator("body").innerText()), "no Mac words");
      ok((await page.getByRole("navigation", { name: "Main" }).boundingBox()).x < 40, "no room is left for a Mac's window buttons");
      await a.name("dgx-h100").click();
      await words();
      await a.shot("windows-hosts");
      await page.keyboard.press("Control+Shift+F");
      ok(await page.locator(".find-name").evaluate((e) => e === document.activeElement), "Ctrl+Shift+F finds in a list too");
      await a.nav("Keys");
      await a.name("team_rsa").click();
      await a.button("Show in File Explorer").waitFor();
      await words();
      await settings(a, "Terminal");
      same(await page.getByText("Option as the Meta key").count(), 0, "Mac-only settings");
      same(await page.getByLabel("Font", { exact: true }).locator("option", { hasText: "Consolas" }).count(), 1, "Windows fonts");
      const seen = [];
      for (const n of await page.locator(".name").all()) {
        await n.click();
        await words();
        seen.push(await page.locator(".panel").innerText());
      }
      for (const w of ["Windows Credential Manager", "Ask for Windows Hello"]) ok(seen.some((s) => s.includes(w)), w);
      await a.nav("Ports");
      await words();
      await a.button("New port").first().click();
      await page.getByLabel("Port on this PC").waitFor();
      await words();
      await page.keyboard.press("Escape");
    });
    await step("a new host speaks of X servers for Windows", async () => {
      await a.nav("Hosts");
      await page.keyboard.press("Control+Shift+N");
      const sheet = page.getByRole("dialog");
      await sheet.waitFor();
      const all = async () => ok(!/Keychain|Finder|XQuartz|Touch ID|\bMac\b/.test(await sheet.innerText()), "no Mac words");
      await all();
      await sheet.getByRole("button", { name: "Advanced" }).click();
      await sheet.getByText("free VcXsrv running on this PC").waitFor();
      await all();
      await page.keyboard.press("Escape");
      await sheet.waitFor({ state: "detached" });
    });
    await step("app shortcuts use Ctrl+Shift", async () => {
      await page.keyboard.press("Control+Shift+K");
      await page.getByLabel("Find a host, key or command").fill("dgx");
      await page.keyboard.press("Enter");
      await trust(a);
      await a.state("Connected");
    });
    await step("Ctrl with a letter still reaches the shell", async () => {
      await a.type("cat -v");
      await page.keyboard.press("Control+v");
      await page.keyboard.press("Control+k");
      await page.keyboard.press("Enter");
      await a.sees("^K");
      // Ctrl+Shift+- is Ctrl+_, which undoes in a shell. It must not shrink the text instead.
      const size = a.db().settings.terminal.fontSize;
      await page.keyboard.press("Control+Shift+Minus");
      await page.keyboard.press("Enter");
      await a.sees("^_");
      same(a.db().settings.terminal.fontSize, size, "text size");
      await interrupt();
      await a.type("echo alive-$((6*7))");
      await a.sees("alive-42");
    });
    await step("Ctrl+C copies a selection, and interrupts without one", async () => {
      await a.type("clear; echo pick-me-up; sleep 60");
      await until(async () => /^pick-me-up/m.test(await a.screen()), "output");
      await page.keyboard.press("Control+Shift+A");
      await page.keyboard.press("Control+c");
      await until(() => a.has("clipboard") && a.file("clipboard").includes("pick-me-up"), "clipboard");
      await interrupt();
      await a.type("echo stopped-$((6*7))");
      await a.sees("stopped-42");
    });
    await step("Ctrl+Shift+V pastes once", async () => {
      // On the clipboard since the step before.
      const last = async () => (await a.screen()).trim().split("\n").at(-1);
      await page.keyboard.press("Control+Shift+V");
      await until(async () => (await last()).includes("$ pick-me-up"), "pasted text", 5000, a);
      await sleep(300);
      same((await last()).split("pick-me-up").length - 1, 1, "times pasted");
      await interrupt();
    });
    await step("split panes, files and typing in all", async () => {
      const count = (n, what) => until(async () => (await page.locator(".pane:not(.pane-off)").count()) === n, what);
      await page.keyboard.press("Control+Shift+D");
      await count(2, "two panes");
      await a.state("Connected");
      await a.type("echo right-$((1+1))");
      await a.sees("right-2");
      await page.keyboard.press("Control+Alt+Shift+KeyI");
      await page.getByText("Typing in all 2 terminals").waitFor();
      await page.waitForTimeout(150); // The same shortcut within 80 ms counts once.
      await page.keyboard.press("Control+Alt+Shift+KeyI");
      await page.getByText("Typing in all 2 terminals").waitFor({ state: "detached" });
      await page.keyboard.press("Control+Shift+W");
      await page.getByRole("dialog").getByRole("button", { name: "Disconnect" }).click();
      await count(1, "one pane");
      await page.keyboard.press("Control+Shift+O");
      const files = page.locator(".files");
      await files.locator(".files-list").waitFor();
      await a.shot("windows-files");
      await files.locator(".files-list").focus();
      await page.keyboard.press("Alt+ArrowUp");
      await files.locator(".file.on", { hasText: "tester" }).waitFor();
      await page.keyboard.press("Control+a");
      const [all, picked] = [files.locator(".file"), files.locator(".file.on")];
      await until(async () => (await all.count()) > 0 && (await all.count()) === (await picked.count()), "all picked");
      await page.keyboard.press("Control+Shift+O");
      await files.waitFor({ state: "detached" });
      await term.click();
    });
    await step("the files of this PC are copied with Ctrl and an arrow, and deleted into the Recycle Bin", async () => {
      const [left, right] = [page.locator(".side").nth(0), page.locator(".side").nth(1)];
      const file = (side, n) => side.locator(".file").filter({ has: page.getByText(n, { exact: true }) });
      const words = async () => ok(!/Keychain|Finder|\bMac\b|the Bin\b|[\u2318\u21e7\u2325]/.test(await page.locator("body").innerText()), "no Mac words");
      const n = `pc-${Math.random().toString(36).slice(2, 8)}.txt`;
      a.write(n, "from this PC\n");
      await a.nav("Files");
      await file(left, n).waitFor();
      ok((await left.locator(".side-head").innerText()).includes("This PC"), "this PC");
      ok((await left.locator(".crumbs").innerText()).startsWith("This PC"), "the way up ends at this PC");
      await words();
      await right.getByRole("button", { name: "dgx-h100" }).click();
      await right.locator(".files-list").waitFor();
      await file(left, n).click();
      await page.keyboard.press("Control+ArrowRight");
      await file(right, n).waitFor();
      await file(left, n).click({ button: "right" });
      await page.getByRole("menuitem", { name: "Show in File Explorer" }).waitFor();
      await page.getByRole("menuitem", { name: /^Copy to dgx-h100.*Ctrl\+\u2192/ }).waitFor();
      await a.shot("windows-copying");
      await page.getByRole("menuitem", { name: "Move to the Recycle Bin" }).click();
      await page.getByText(`Moved ${n} to the Recycle Bin.`).waitFor();
      await words();
      await file(right, n).click();
      await page.keyboard.press("Delete");
      await page.getByText("There is no Recycle Bin to bring").waitFor();
      await a.button("Delete", page.getByRole("dialog")).click();
      await file(right, n).waitFor({ state: "detached" });
      await a.nav("Access");
      await words();
      await page.getByRole("tab", { name: /dgx-h100/ }).click();
      await term.click();
    });
    await step("find, zoom, tabs and close", async () => {
      await page.keyboard.press("Control+Shift+F");
      await page.getByLabel("Find in terminal").fill("pick-me");
      await page.getByText(/\d of \d/).waitFor();
      await page.keyboard.press("Escape");
      const size = a.db().settings.terminal.fontSize;
      await page.keyboard.press("Control+=");
      await until(() => a.db().settings.terminal.fontSize === size + 1, "zoom saved");
      await page.keyboard.press("Control+0");
      await term.click({ button: "right", position: { x: 300, y: 200 } });
      await page.getByRole("menuitem", { name: /^Copy.*Ctrl\+Shift\+C/ }).waitFor();
      await a.shot("windows-session");
      await page.keyboard.press("Escape");
      await openHost(a, "vault");
      await page.locator(".pane:not(.pane-off)").getByRole("textbox").first().waitFor();
      await page.keyboard.press("Control+Alt+1");
      await page.getByRole("tab", { name: /dgx-h100/, selected: true }).waitFor();
      await page.keyboard.press("Control+Tab");
      await page.getByRole("tab", { name: /vault/, selected: true }).waitFor();
      await page.keyboard.press("Control+Alt+1");
      await page.keyboard.press("Control+Shift+W");
      await page.getByRole("heading", { name: "Disconnect from dgx-h100?" }).waitFor();
      await a.button("Cancel").click();
    });
    return a;
  },

  async sudo(step) {
    const a = await app(browser, base, "sudo");
    const { page } = a;
    const profile = (name) => a.db().hosts.find((h) => h.name === name).profiles[0];
    const offer = page.locator(".pane:not(.pane-off) .offer");
    const ask = async (what) => {
      await a.type(`sudo -k; sudo echo ${what}-$((6*7))`);
      await offer.waitFor();
    };
    await step("a password can be saved where sudo asks for it", async () => {
      await openHost(a, "dgx-h100");
      await trust(a);
      await a.state("Connected");
      same(await offer.count(), 0, "offers at an ordinary prompt");
      await ask("first");
      const [o, t] = [await offer.boundingBox(), await page.locator(".pane:not(.pane-off) .xterm-screen").boundingBox()];
      // Under the usual shell line and the notice sudo shows the first time, just after the prompt itself.
      const lines = (await a.screen()).split("\n");
      const row = lines.findIndex((l) => l.startsWith("[sudo] password for tester:"));
      const height = t.height / (await page.evaluate(() => window.terminalRows()));
      ok(row > 0 && Math.abs(o.y + o.height / 2 - (t.y + (row + 0.5) * height)) < height / 2 && o.x > t.x + 150 && o.x < t.x + 420, `beside the prompt: row ${row}, ${JSON.stringify(o)}`);
      await a.shot("sudo-save");
      await a.button("Save password\u2026").click();
      await page.getByLabel("Password for tester on dgx-h100").fill("not it");
      await a.shot("sudo-form");
      await a.button("Enter and save").click();
      await a.button("Not accepted. Try another password\u2026").waitFor();
      ok(!profile("dgx-h100").hasSavedPassword, "a refused password is not kept");
      await page.keyboard.press("Meta+Enter");
      await page.getByLabel("Password for tester on dgx-h100").fill(PASSWORD);
      await page.keyboard.press("Enter");
      await a.sees("first-42");
      same(await offer.count(), 0, "offers left over");
      await until(() => profile("dgx-h100").hasSavedPassword, "saved once accepted", 9000);
    });
    await step("one click enters the saved password, and so does the keyboard", async () => {
      await ask("click");
      await a.shot("sudo-saved");
      await a.button("Enter saved password").click();
      await a.sees("click-42");
      await ask("keys");
      await page.keyboard.press("Meta+Enter");
      await a.sees("keys-42");
      ok(!(await a.screen()).includes(PASSWORD) && !a.file("data/patchbay.json").includes(PASSWORD), "it is shown and stored nowhere else");
      await a.type("echo typing-$((5*5))");
      await a.sees("typing-25");
    });
    await step("typing it yourself puts the button away", async () => {
      await ask("hand");
      await page.keyboard.type("c");
      await until(async () => !(await offer.count()), "gone at the first letter");
      await a.type(PASSWORD.slice(1));
      await a.sees("hand-42");
    });
    await step("it is out of the way while looking back, and there again after", async () => {
      await a.type("seq 200");
      await a.sees("200");
      await ask("scroll");
      await page.locator(".pane:not(.pane-off) .xterm-screen").hover();
      await page.mouse.wheel(0, -600);
      await until(async () => !(await offer.count()), "hidden");
      await page.mouse.wheel(0, 2000);
      await offer.waitFor();
      await page.keyboard.press("Control+c");
      await until(async () => !(await offer.count()), "gone with the prompt");
    });
    await step("other passwords are not offered this one", async () => {
      for (const line of ["ada@inner\\047s password: ", "[sudo] password for root: ", "Enter password: "]) {
        await a.type(`clear; printf '${line}'; read -r x`);
        await a.sees(line.replace("\\047", "'"));
        await sleep(200);
        same(await offer.count(), 0, `offers at ${line}`);
        await page.keyboard.press("Enter");
      }
    });
    await step("it works inside tmux, and in several panes at once", async () => {
      await a.type("clear; tmux new -s offer");
      await a.sees("[offer]");
      await ask("tmux");
      await a.button("Enter saved password").click();
      await a.sees("tmux-42");
      await a.type("tmux kill-server");
      await a.sees("[server exited]");
      await page.keyboard.press("Meta+d");
      await until(async () => (await page.locator(".pane:not(.pane-off)").count()) === 2, "two panes");
      await a.state("Connected");
      await page.keyboard.press("Meta+Alt+KeyI");
      await a.type("clear; sudo -k; sudo echo both-$((6*7))");
      await until(async () => (await offer.count()) === 2, "one in each pane");
      await a.shot("sudo-panes");
      await a.button("Enter saved password").first().click();
      await until(async () => (await a.screen(0)).includes("both-42"), "the first pane");
      ok(!(await a.screen(1)).includes("both-42"), "each is answered by itself");
      await a.button("Enter saved password").click();
      await until(async () => (await a.screen(1)).includes("both-42"), "the second pane");
    });
    await step("Touch ID comes first if it is on", async () => {
      await settings(a, "Protection");
      await page.getByText("Ask for Touch ID before").click();
      await until(() => a.db().settings.touchId, "on");
      await tab(a, "dgx-h100").click();
      await page.getByText("Typing in all 2 terminals").click();
      await page.locator(".pane:not(.pane-off) .term").first().click();
      await ask("touch");
      await page.keyboard.press("Meta+Enter");
      await a.sees("touch-42");
    });
    await step("the button can be switched off, and the password forgotten", async () => {
      await settings(a, "Protection");
      await page.getByText("Offer the saved password when sudo asks for it").click();
      await until(() => a.db().settings.offerPasswords === false, "saved");
      await tab(a, "dgx-h100").click();
      await a.type("clear; sudo -k; sudo echo off-$((6*7))");
      await a.sees("password for tester");
      await sleep(300);
      same(await offer.count(), 0, "offers");
      await page.keyboard.press("Control+c");
      await editHost(a, "dgx-h100");
      await page.getByRole("dialog").getByRole("button", { name: "Advanced" }).click();
      await page.getByText("A password is saved in Keychain.").waitFor();
      await a.shot("sudo-host");
      await page.getByRole("dialog").getByRole("button", { name: "Forget" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Save", exact: true }).click();
      await until(() => !profile("dgx-h100").hasSavedPassword, "forgotten");
    });
    return a;
  },

  async databases(step) {
    const a = await app(browser, base, "databases", { home: scratch({ config: `Host store\n  HostName localhost\n  Port 2401\n  User tester\n  IdentityFile ~/.ssh/id_ed25519\n` }) });
    const { page } = a;
    const panel = page.locator(".panel");
    const sheet = page.getByRole("dialog");
    const terminal = (text) => until(async () => (await page.evaluate(() => window.terminalText())).includes(text), `"${text}" in the terminal`);
    await a.nav("Hosts");
    await step("a password for sudo is kept apart, and the IP address is known after a visit", async () => {
      await panel.getByRole("button", { name: "Not saved" }).first().click();
      await sheet.getByLabel("Password for sudo").fill(PASSWORD);
      await a.button("Save", sheet).click();
      await sheet.waitFor({ state: "detached" });
      await panel.getByText("Sudo", { exact: true }).waitFor();
      const p = a.db().hosts[0].profiles[0];
      same([p.hasSavedPassword, p.hasSavedSudo], [false, true], "which are saved");
      await openHost(a, "store");
      await trust(a);
      await a.state("Connected");
      await a.type("sudo -k; sudo id -un");
      await a.button(/^Enter saved password/).click();
      await terminal("root");
      await a.nav("Hosts");
      await panel.getByText("127.0.0.1", { exact: true }).or(panel.getByText("::1", { exact: true })).waitFor();
    });
    await step("a database opens and signs in with one click", async () => {
      await a.button("Add a database", panel).click();
      await sheet.getByLabel("Username", { exact: true }).fill("app");
      await sheet.getByLabel("Password", { exact: true }).fill("my secret");
      await sheet.getByLabel("Database", { exact: true }).fill("shop");
      await sheet.getByText("Connects to store, runs mysql there and enters the password for you.").waitFor();
      await a.shot("database-new");
      await a.dark("database-new-dark");
      await a.button("Save and open", sheet).click();
      await terminal("mysql>");
      await page.keyboard.type("show tables;\n");
      await terminal("mysql_things");
      await tab(a, "shop").waitFor();
      await a.shot("database-open");
      ok(!(await page.evaluate(() => window.terminalText())).includes("my secret"), "the password is on the screen");
      await a.nav("Hosts");
      await a.button("Open shop", panel).click();
      same(await page.getByRole("tab", { name: /shop/ }).count(), 1, "tabs for the same database");
      await a.nav("Hosts");
      await a.shot("database-details");
      await a.dark("database-details-dark");
    });
    await step("a system user opens it through sudo, without a password of its own", async () => {
      await a.button("Add another", panel).click();
      await sheet.getByText("PostgreSQL").click();
      await sheet.getByText("As a system user").click();
      same(await sheet.getByLabel("User of the server").inputValue(), "postgres", "the usual user");
      await sheet.getByLabel("Name", { exact: true }).fill("Orders");
      await a.button("Save and open", sheet).click();
      await terminal("postgres=#");
    });
    await step("a wrong password is said plainly and asked for again", async () => {
      await a.nav("Hosts");
      await a.button("Add another", panel).click();
      await sheet.getByText("MongoDB").click();
      await sheet.getByLabel("Username", { exact: true }).fill("app");
      await sheet.getByLabel("Password", { exact: true }).fill("from last year");
      await sheet.getByLabel("Database", { exact: true }).fill("shop");
      await sheet.getByLabel("Name", { exact: true }).fill("Events");
      await a.button("Save and open", sheet).click();
      await page.getByText("MongoDB did not accept the password for app.").waitFor({ timeout: 15000 });
      await a.shot("database-refused");
      await page.locator(".ended").getByRole("button", { name: /Reconnect/ }).click();
      await page.getByLabel(/^Password/).fill("mongo secret");
      await page.keyboard.press("Enter");
      await terminal("shop>");
    });
    await step("passwords are shown and copied only after the owner says so, each time", async () => {
      await a.nav("Hosts");
      const asked = (what) => {
        same(a.file("asked").trim(), `Touch ID\nshow the password of ${what}`, "what the system asked");
        execFileSync("rm", [join(a.home, "asked")]);
      };
      a.write("say-no", "");
      await a.button("Show the sudo password of store", panel).click();
      await page.getByText("You were not recognised, so the password stayed hidden.").waitFor();
      same(await panel.getByText(PASSWORD).count(), 0, "shown anyway");
      execFileSync("rm", [join(a.home, "say-no")]);
      asked("sudo on store");
      await a.button("Show the sudo password of store", panel).click();
      await panel.getByText(PASSWORD).waitFor();
      asked("sudo on store");
      await a.button("Hide the sudo password of store", panel).click();
      await panel.getByText(PASSWORD).waitFor({ state: "detached" });
      await a.button("Options for shop", panel).click();
      await page.getByRole("menuitem", { name: "Copy password" }).click();
      await until(() => a.has("clipboard") && a.file("clipboard").includes("my secret"), "the copy");
      asked("shop on store");
      await a.engine("copy_text", { text: "something else" });
      execFileSync("sh", ["-c", `echo cleared > "${join(a.home, "clipboard")}"`]);
    });
    await step("its port opens on this Mac without getting in the way of a local one", async () => {
      await a.button("Options for shop", panel).click();
      await page.getByRole("menuitem", { name: /Use it from this Mac/ }).click();
      await page.getByText("localhost:13306 on this Mac leads to port 3306 on store.").waitFor();
      await until(async () => (await greeting(13306)).includes("8.0"), "MySQL to answer on this Mac");
      await a.button("Close port").click();
    });
    await step("deleting one forgets its password and nothing else", async () => {
      await a.nav("Hosts");
      await a.button("Options for Orders", panel).click();
      await page.getByRole("menuitem", { name: /^Delete/ }).click();
      await a.button("Delete entry", sheet).click();
      await until(() => a.db().databases.length === 2, "two left");
      // Shortcuts wait until a question is out of the way.
      await page.locator("dialog[open]").waitFor({ state: "detached" });
      await page.keyboard.press("Meta+k");
      await page.getByRole("combobox").or(page.locator("dialog[open] input")).first().fill("events");
      await page.getByText("Events, MongoDB on store").waitFor();
      await page.keyboard.press("Escape");
    });
    return a;
  },

  async access(step) {
    const entry = (name, port, user) => `Host ${name}\n  HostName 127.0.0.1\n  Port ${port}\n  User ${user}\n  IdentityFile ~/.ssh/id_ed25519\n`;
    const a = await app(browser, base, "access", { home: scratch({ config: entry("box", 2201, "keeper") + entry("store", 2401, "tester") + entry("gone", 1, "nobody") }) });
    const { page } = a;
    const panel = page.locator(".panel");
    const dialog = page.getByRole("dialog");
    const inside = (container, user, command) => execFileSync("docker", ["exec", "-u", user, container, "sh", "-c", command], { encoding: "utf8" });
    const file = (user) => `/home/${user}/.ssh/authorized_keys`;
    // Somebody who has left, with a key on both servers.
    execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-C", "sam@old-laptop", "-f", join(a.home, "sam")]);
    const line = `from="10.9.*",no-pty ${a.file("sam.pub").trim()}`;
    const [box, store] = [["patchbay-test-sshd", "keeper"], ["patchbay-test-databases", "tester"]];
    for (const [c, user] of [box, store]) inside(c, user, `sed -i '/old-laptop/d' ${file(user)}; echo '${line}' >> ${file(user)}`);
    const there = ([c, user]) => inside(c, user, `grep -c old-laptop ${file(user)} || true`).trim();
    await step("a server lists every key that opens it, and says which are yours", async () => {
      await a.nav("Access");
      await a.name("box").click();
      await a.button("Check who can get in", panel).click();
      await trust(a);
      await panel.getByText(/^7 keys open keeper on box\. 6 are yours\.$/).waitFor();
      const row = (name) => panel.getByRole("listitem").filter({ hasText: name });
      await row("sam@old-laptop").getByText('from="10.9.*",no-pty').waitFor();
      await row("team_rsa").getByText("Last used 3 Dec 2026 from 10.0.0.4").or(row("team_rsa").getByText("Last used 3 December 2026 from 10.0.0.4")).waitFor();
      same(await row("id_ed25519").getByRole("button").count(), 0, "ways to lock oneself out");
      await a.shot("access-light");
    });
    await step("a name finds every server where that person can get in", async () => {
      await a.button("Check all").click();
      await a.button("store needs you").click();
      await trust(a);
      await until(() => a.db().access.length === 2, "both are known");
      await a.name("gone").click();
      await panel.getByRole("alert").waitFor();
      await page.getByPlaceholder("Type to find a server or a key").fill("sam@");
      same(await page.getByRole("option").count(), 2, "servers with that key");
      await a.name("box").click();
      await a.dark("access-found-dark");
    });
    await step("one key is taken off all servers at once, and can be put back", async () => {
      await a.name("box").click();
      await a.button("Remove sam@old-laptop", panel).click();
      await dialog.getByText("Whoever has this key can no longer sign in as keeper.").waitFor();
      await dialog.getByText("Also remove it from store").click();
      await a.shot("access-remove");
      await a.button("Remove key", dialog).click();
      await page.getByText("Removed sam@old-laptop from 2 servers.").waitFor();
      same([there(box), there(store)], ["0", "0"], "lines left");
      await a.button("Undo").click();
      await until(() => there(box) === "1" && there(store) === "1", "both are back");
      ok(inside(...box, `cat ${file("keeper")}`).includes(line), "with its limits");
      await until(async () => (await panel.getByText("sam@old-laptop").count()) === 1, "and shown again");
      await a.button("Remove sam@old-laptop", panel).click();
      await a.button("Remove key", dialog).click();
      await page.getByText("Removed sam@old-laptop from box.").waitFor();
      same([there(box), there(store)], ["0", "1"], "only from this one");
    });
    await step("the page is there from a host's menu too, and forgets a host that is deleted", async () => {
      await a.nav("Hosts");
      await fromMenu(a, "store", "Who can get in");
      await panel.getByText(/keys open tester on store/).waitFor();
      await editHost(a, "gone").then(() => page.keyboard.press("Escape"));
      await a.nav("Hosts");
      await fromMenu(a, "box", /^Delete/);
      await a.button("Delete host", dialog).click();
      await until(() => a.db().access.length === 1, "its list is gone");
      for (const [c, user] of [box, store]) inside(c, user, `sed -i '/old-laptop/d' ${file(user)}`);
    });
    return a;
  },

  async plain(step) {
    const a = await app(browser, base, "plain", { home: scratch({ config: "Host lab\n  HostName 127.0.0.1\n  Port 2201\n  User tester\n  IdentityFile ~/.ssh/id_ed25519\n" }) });
    const { page } = a;
    const panel = page.locator(".panel");
    const dialog = page.getByRole("dialog");
    const foot = page.locator(".sessions .foot");
    const terminal = (text) => until(async () => (await page.evaluate(() => window.terminalText())).includes(text), `"${text}" in the terminal`);
    const kind = (name) => dialog.getByText(name, { exact: true }).click();
    // The far end of a serial cable, with a switch on it that has never been told a password by anyone else.
    const far = spawn("python3", ["-I", "-u", "-c", `
import os, pty, tty
m, s = pty.openpty()
tty.setraw(s)
print(os.ttyname(s), flush=True)
line, asked = b"", False
while True:
    for c in os.read(m, 1024):
        if c != 13:
            line += bytes([c])
            if not asked: os.write(m, bytes([c]))
            continue
        os.write(m, b"\\r\\n")
        if asked: os.write(m, b"switch#" if line == b"enable me" else b"% Bad secrets\\r\\nswitch>")
        else: os.write(m, b"Password: " if line == b"enable" else b"switch>")
        asked, line = not asked and line == b"enable", b""
`]);
    let port = "";
    far.stdout.on("data", (d) => (port += d));
    await step("Telnet is one choice in the form, says that nothing is encrypted, and hides what needs SSH", async () => {
      await until(() => port.includes("\n"), "the far end of the cable");
      port = port.trim();
      await a.nav("Hosts");
      await a.button("New host").click();
      await kind("Telnet");
      await dialog.getByText("Nothing is encrypted with Telnet.").waitFor();
      same(await dialog.getByLabel("Port", { exact: true }).inputValue(), "23", "the usual port");
      for (const gone of ["Sign in with", "Key", "Password for sudo"]) same(await dialog.getByLabel(gone, { exact: true }).count(), 0, gone);
      same(await dialog.getByText("Keep programs running when I disconnect").count(), 0, "tmux");
      await dialog.getByLabel("Address", { exact: true }).fill("telnet 127.0.0.1 2301");
      await dialog.getByLabel("Address", { exact: true }).blur();
      same([await dialog.getByLabel("Address", { exact: true }).inputValue(), await dialog.getByLabel("Port", { exact: true }).inputValue()], ["127.0.0.1", "2301"], "from the command");
      await dialog.getByLabel("Name", { exact: true }).fill("old switch");
      await a.button("Test connection").click();
      await dialog.getByText("It answers.").waitFor();
      await a.shot("plain-telnet");
      await a.button("Save and connect").click();
      await a.state("Connected");
      await terminal("login: ");
      const p = a.db().hosts.find((h) => h.name === "old switch").profiles[0];
      same([p.protocol, p.port, p.auth, p.keyId], ["telnet", 2301, "password", null], "what is saved");
    });
    await step("the saved password goes in with one click there too", async () => {
      await a.type("tester");
      await terminal("Password:");
      await a.button(/^Save password/).click();
      await page.locator(".offer-form input").fill(PASSWORD);
      await a.button("Enter and save").click();
      await terminal("$ ");
      await a.type("echo over-$((6*7))");
      await a.sees("over-42");
      await until(() => a.db().hosts.find((h) => h.name === "old switch").profiles[0].hasSavedPassword, "saved");
      await foot.getByText("Not encrypted").waitFor();
      for (const gone of ["Files", "Status"]) same(await foot.getByRole("button", { name: gone }).count(), 0, gone);
      await a.shot("plain-telnet-session");
      await page.keyboard.press("Meta+Shift+f");
      await page.getByText("Files and status need SSH. This connection uses Telnet.").waitFor();
    });
    await step("a host with Telnet offers only what works there", async () => {
      await a.nav("Hosts");
      await panel.getByText("Nothing is encrypted").waitFor();
      for (const gone of ["Files", "Status"]) same(await panel.getByRole("button", { name: gone, exact: true }).count(), 0, gone);
      same([await panel.getByText("Sudo").count(), await panel.getByText("Add a database").count()], [0, 0], "sudo and databases");
      await a.name("old switch").click({ button: "right" });
      const items = await page.getByRole("menuitem").allTextContents();
      ok(!items.some((t) => /Files|status|Run a command|New port|database|Open in|another key|Put a key|get in/i.test(t)), `not in the menu: ${items}`);
      ok(items.some((t) => /Edit/.test(t)) && items.some((t) => /New session/.test(t)), "still in the menu");
      await page.keyboard.press("Escape");
      await a.nav("Access");
      same(await page.locator(".name").count(), 1, "servers whose keys can be read");
      await a.nav("Commands");
      await a.button("Run on hosts").first().click();
      same(await dialog.getByRole("checkbox").count(), 1, "hosts a command can run on");
      await page.keyboard.press("Escape");
      await a.nav("Hosts");
      if ((await a.name("old switch").getAttribute("aria-selected")) !== "true") await a.name("old switch").click();
      await a.dark("plain-host-dark");
    });
    await step("a serial port is chosen from a list, or by its path", async () => {
      await a.nav("Hosts");
      await a.button("New host").click();
      await dialog.getByLabel("Address", { exact: true }).fill("kept.example.edu");
      await kind("Serial port");
      const list = dialog.getByLabel("Port", { exact: true });
      await list.selectOption({ label: "Another port\u2026" });
      await list.fill(port);
      await kind("SSH");
      same([await dialog.getByLabel("Address", { exact: true }).inputValue(), await list.inputValue()], ["kept.example.edu", "22"], "what was typed for SSH");
      await kind("Serial port");
      await list.selectOption({ label: "Another port\u2026" });
      same(await list.inputValue(), port, "the path is still there");
      await dialog.getByLabel("Speed", { exact: true }).fill("9600");
      await dialog.getByLabel("Name", { exact: true }).fill("core switch");
      await dialog.getByRole("button", { name: "Advanced" }).click();
      await dialog.getByLabel("Parity", { exact: true }).selectOption("even");
      await dialog.getByLabel("Data bits", { exact: true }).selectOption("7");
      await a.shot("plain-serial");
      await a.button("Save and connect").click();
      await a.state("Connected");
      const p = a.db().hosts.find((h) => h.name === "core switch").profiles[0];
      same([p.protocol, p.hostname, p.port, p.line.speed, p.line.parity, p.line.dataBits], ["serial", port, 0, 9600, "even", 7], "what is saved");
    });
    await step("it is a terminal like any other, but only once", async () => {
      await a.type("");
      await terminal("switch>");
      await a.type("enable");
      await terminal("Password:");
      await a.button(/^Save password/).click();
      await page.getByText("Password for core switch").waitFor();
      await page.locator(".offer-form input").fill("enable me");
      await a.button("Enter and save").click();
      await terminal("switch#");
      await foot.getByText("7E1").waitFor();
      await until(() => a.db().hosts.find((h) => h.name === "core switch").profiles[0].hasSavedPassword, "saved");
      await foot.getByRole("button", { name: "Send a break" }).click();
      same(await foot.getByRole("button", { name: "Split" }).count(), 0, "no second one beside it");
      await a.shot("plain-serial-session");
      await page.keyboard.press("Meta+d");
      await page.getByText("A serial port can only be open once.").waitFor();
      await a.nav("Hosts");
      await a.name("core switch").click();
      await panel.getByText("7 data bits, even parity, 1 stop bit").waitFor();
      await a.button("Check reachability").click();
      await panel.getByText("Plugged in").waitFor();
      await a.shot("plain-serial-host");
      await foot.getByRole("button", { name: "Disconnect" }).or(tab(a, "core switch")).first().click();
      await foot.getByRole("button", { name: "Disconnect" }).click();
      await a.state("Not connected");
      far.kill();
    });
    await step("a cable that is gone is said in plain words", async () => {
      await editHost(a, "core switch");
      const list = dialog.getByLabel("Port", { exact: true });
      await list.selectOption({ label: "Another port\u2026" });
      await list.fill("/dev/cu.usbserial-nothing");
      await a.button("Test connection").click();
      await dialog.getByText("cu.usbserial-nothing is not plugged in.").waitFor();
      await a.button("Save", dialog).click();
      await a.button("Check reachability").click();
      await panel.getByText("Not plugged in").waitFor();
    });
    far.kill();
    return a;
  },

  async ftp(step) {
    let a = await app(browser, base, "ftp", { size: { width: 1280, height: 800 }, home: scratch({ config: "Host lab\n  HostName 127.0.0.1\n  Port 2201\n  User tester\n  IdentityFile ~/.ssh/id_ed25519\n" }) });
    let page, panel, dialog, left, right;
    const bind = () => {
      page = a.page;
      panel = page.locator(".panel");
      dialog = page.getByRole("dialog");
      [left, right] = [page.locator(".side").nth(0), page.locator(".side").nth(1)];
    };
    bind();
    const dir = `/home/tester/ui-${Math.random().toString(36).slice(2, 10)}`;
    const docker = (...c) => execFileSync("docker", ["exec", "patchbay-test-sshd", ...c], { encoding: "utf8" });
    const file = (side, n) => side.locator(".file", { has: page.locator(".file-name", { hasText: new RegExp(`^${n.replace(/[.()]/g, "\\$&")}`) }) });
    const list = (side) => side.locator(".files-list");
    const choose = (name) => dialog.getByText(name, { exact: true }).click();
    const field = (n) => dialog.getByLabel(n, { exact: true });
    const goTo = async (side, path) => {
      await side.locator(".crumbs button").last().click();
      await side.getByLabel(/^Folder on/).fill(path);
      await page.keyboard.press("Enter");
    };
    const drag = async (from, to) => {
      const [f, t] = [await from.boundingBox(), await to.boundingBox()];
      await page.mouse.move(f.x + 60, f.y + f.height / 2);
      await page.mouse.down();
      await page.mouse.move(f.x + 80, f.y + f.height / 2 + 4, { steps: 3 });
      await page.mouse.move(t.x + t.width / 2, t.y + t.height / 2, { steps: 8 });
      await page.mouse.up();
    };
    await step("FTP is one choice in the form, encrypted unless one says otherwise", async () => {
      docker("sh", "-c", `mkdir -p ${dir}/www && echo theirs > ${dir}/index.html && chown -R tester: ${dir}`);
      execFileSync("mkdir", ["-p", join(a.home, "Documents")]);
      a.write("Documents/notes.txt", "notes\n");
      await a.nav("Hosts");
      await a.button("New host").click();
      await choose("FTP");
      for (const gone of ["Sign in with", "Key", "Password for sudo"]) same(await field(gone).count(), 0, gone);
      same(await dialog.getByText("Keep programs running when I disconnect").count(), 0, "tmux");
      same(await field("Port").inputValue(), "21", "the usual port");
      await choose("TLS from the start");
      same(await field("Port").inputValue(), "990", "its usual port");
      await choose("None");
      same(await field("Port").inputValue(), "21", "back again");
      await dialog.getByText(/^Anyone on the way can read your files and your password/).waitFor();
      await a.shot("ftp-form-open");
      await choose("TLS");
      same(await dialog.getByText(/^Anyone on the way/).count(), 0, "the warning");
    });
    await step("a pasted link fills it in, and the test shows the certificate before a password is sent", async () => {
      await field("Address").fill("ftp://tester@127.0.0.1:2303/pub");
      await field("Address").blur();
      same([await field("Address").inputValue(), await field("Port").inputValue(), await field("Username").inputValue()], ["127.0.0.1", "2303", "tester"], "from the link");
      await field("Name").fill("web space");
      await field("Password").fill(PASSWORD);
      await a.button("Test connection").click();
      await dialog.getByText("The certificate of this server cannot be checked").waitFor();
      await dialog.getByText("Your password has not been sent yet.").waitFor();
      const real = docker("sh", "-c", "openssl s_client -connect 127.0.0.1:2303 -starttls ftp < /dev/null 2> /dev/null | openssl x509 -noout -fingerprint -sha256").trim().split("=")[1];
      ok((await dialog.locator(".prints").innerText()).includes(real), "the fingerprint openssl shows");
      await dialog.locator(".prints").scrollIntoViewIfNeeded();
      await a.shot("ftp-certificate");
      await a.button("Just this once", dialog).click();
      await dialog.getByText("It works. Signed in with password.").waitFor();
      await dialog.getByText("TLS 1.2").waitFor();
      same(a.db().certificates, [], "just this once");
      await dialog.locator(".test-ok").scrollIntoViewIfNeeded();
      await a.shot("ftp-form");
      await a.dark("ftp-form-dark");
    });
    await step("connecting opens its files beside this Mac, with no terminal", async () => {
      await a.button("Save and connect").click();
      await right.getByText("The certificate of this server cannot be checked").waitFor();
      await a.shot("ftp-certificate-files");
      await a.dark("ftp-certificate-files-dark");
      await trust(a);
      await list(right).waitFor();
      ok((await right.locator(".side-head").innerText()).startsWith("web space"), "on the right");
      ok((await left.locator(".side-head").innerText()).startsWith("This Mac"), "this Mac on the left");
      same(await page.getByRole("tab").count(), 0, "terminals");
      same(await right.getByText("Not encrypted").count(), 0, "a warning");
      const h = a.db().hosts.find((x) => x.name === "web space").profiles[0];
      same([h.protocol, h.encryption, h.port, h.auth, h.keyId, h.hasSavedPassword], ["ftp", "tls", 2303, "password", null, true], "what is saved");
      await until(() => a.db().certificates.map((c) => c.port).join() === "2303", "trusted");
    });
    await step("files go there and back by dragging", async () => {
      await goTo(right, dir);
      await file(right, "www").waitFor();
      await file(left, "Documents").dblclick();
      await file(left, "notes.txt").waitFor();
      await drag(file(left, "notes.txt"), list(right));
      await file(right, "notes.txt").waitFor();
      same(docker("cat", `${dir}/notes.txt`), "notes\n", "on the server");
      await drag(file(right, "index.html"), list(left));
      await file(left, "index.html").waitFor();
      same(a.file("Documents/index.html"), "theirs\n", "on this Mac");
      await a.shot("ftp-files");
      await a.dark("ftp-files-dark");
    });
    await step("its menus offer only what works there", async () => {
      await a.button("Upload, make a folder, and more", right).click();
      const inFiles = await page.getByRole("menuitem").allTextContents();
      ok(inFiles.some((t) => /New folder/.test(t)) && !inFiles.some((t) => /another user/.test(t)), `in the files: ${inFiles}`);
      await page.keyboard.press("Escape");
      await right.locator(".side-head button").click();
      const places = await page.getByRole("menu").innerText();
      ok(/lab/.test(places) && /web space/.test(places) && !/another user/.test(places), `places: ${places}`);
      await page.keyboard.press("Escape");
      await a.nav("Hosts");
      await panel.getByText("Encrypted with TLS").waitFor();
      for (const gone of ["Files", "Status"]) same(await panel.getByRole("button", { name: gone, exact: true }).count(), 0, gone);
      same([await panel.getByText("Sudo").count(), await panel.getByText("Add a database").count()], [0, 0], "sudo and databases");
      await a.shot("ftp-host");
      await a.name("web space").click({ button: "right" });
      const items = await page.getByRole("menuitem").allTextContents();
      ok(!items.some((t) => /New session|status|Run a command|New port|database|Open in|another key|Put a key|get in/i.test(t)), `not in the menu: ${items}`);
      ok(items.includes("Files") && items.some((t) => /Edit/.test(t)), "still in the menu");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Meta+k");
      await page.keyboard.type("web space");
      const found = await page.getByRole("option").allInnerTexts();
      ok(found.some((t) => /Files on web space/.test(t)) && !found.some((t) => /Status of web space|get in to web space/.test(t)), `found: ${found}`);
      await page.keyboard.press("Escape");
      await panel.getByRole("button", { name: "Show", exact: true }).click();
      await list(right).waitFor();
      await file(right, "notes.txt").waitFor();
    });
    await step("a guest needs no password, and without encryption that is said", async () => {
      await a.nav("Hosts");
      await a.button("New host").click();
      await choose("FTP");
      await field("Address").fill("127.0.0.1");
      await field("Port").fill("2302");
      await field("Name").fill("open shelf");
      same(await field("Password").count(), 0, "a password for a guest");
      await a.button("Test connection").click();
      await dialog.getByText(/does not offer encryption/).waitFor();
      await dialog.locator(".failure").scrollIntoViewIfNeeded();
      await a.shot("ftp-no-encryption");
      await choose("None");
      same(await field("Port").inputValue(), "2302", "a port of one's own stays");
      await a.button("Test connection").click();
      await dialog.getByText("It works. Signed in as a guest.").waitFor();
      await a.button("Save and connect").click();
      await right.getByRole("heading").getByText("open shelf").waitFor();
      await list(right).waitFor();
      await right.getByText("Not encrypted").waitFor();
      await a.shot("ftp-guest");
      await a.nav("Hosts");
      await a.name("open shelf").click();
      await panel.getByText("Nothing is encrypted").waitFor();
      await panel.getByText("Not needed, signs in as a guest").waitFor();
    });
    await step("a certificate can be forgotten, and is asked about again", async () => {
      await settings(a, "Authorities");
      await page.getByText("127.0.0.1, port 2303").waitFor();
      await a.shot("ftp-trusted");
      await a.button("Ask again about 127.0.0.1, port 2303").click();
      await until(() => a.db().certificates.length === 0, "forgotten");
      await until(async () => !(await page.getByText("127.0.0.1, port 2303").count()), "gone from the list");
      await openHost(a, "web space");
      await trust(a);
      await list(right).waitFor();
      await until(() => a.db().certificates.length === 1, "trusted again");
    });
    await step("another certificate than before is a warning that has to be read", async () => {
      a.stop();
      const d = a.db();
      const real = d.certificates[0].fingerprint;
      d.certificates[0].fingerprint = real.split(":").reverse().join(":");
      a.write("data/patchbay.json", JSON.stringify(d));
      a = await app(browser, base, "ftp", { size: { width: 1280, height: 800 }, home: a.home });
      bind();
      await openHost(a, "web space");
      await right.getByText("This server is not the one you trusted before").waitFor();
      const prints = await right.locator(".prints").innerText();
      ok(prints.includes(real) && prints.includes(d.certificates[0].fingerprint), "both are shown");
      await a.shot("ftp-changed");
      await a.dark("ftp-changed-dark");
      const go = a.button("Replace the certificate and connect");
      ok(await go.isDisabled(), "it takes a tick");
      await right.getByText("I have confirmed the new certificate").click();
      await go.click();
      await right.getByText(/^Password for tester on/).or(list(right)).first().waitFor();
      await until(() => a.db().certificates[0].fingerprint === real, "replaced");
      docker("rm", "-rf", dir);
    });
    return a;
  },

  async telling(step) {
    const entry = (name, user) => `Host ${name}\n  HostName 127.0.0.1\n  Port 2201\n  User ${user}\n  IdentityFile ~/.ssh/id_ed25519\n`;
    const a = await app(browser, base, "telling", { home: scratch({ config: entry("lab", "tester") + entry("dgx", "pilot") }) });
    const { page } = a;
    const panel = page.locator(".panel");
    const inside = (command) => execFileSync("docker", ["exec", "-u", "pilot", "patchbay-test-sshd", "sh", "-c", `export HOME=/home/pilot; cd; ${command}`]);
    const told = () => (a.has("notified") ? a.file("notified").trim().split("\n").map((l) => JSON.parse(l)) : []);
    const away = (yes) => page.evaluate((y) => { document.hasFocus = () => !y; if (!y) dispatchEvent(new Event("focus")); }, yes);
    const terminal = (text) => until(async () => (await page.evaluate(() => window.terminalText())).includes(text), `"${text}" in the terminal`);
    inside("rm -f gpu-free disk programs");
    await a.engine("save_settings", { ...a.db().settings, tellAfter: 2 });
    await page.evaluate(() => { window.watchEvery = 2; window.emit("changed"); });
    await step("the first long command offers to tell, and macOS is asked only then", async () => {
      await openHost(a, "lab");
      await trust(a);
      await a.state("Connected");
      await terminal("$");
      await a.type("sleep 3");
      await page.getByText("Want to know when sleep 3 is done?").waitFor();
      ok(!a.has("notifications"), "nothing was asked before");
      await a.button("Tell me").click();
      await until(() => a.has("notifications"), "macOS is asked");
      await until(() => a.db().settings.tellOffered, "never offered again");
    });
    await step("a command that takes long is announced while the user is elsewhere, and a click leads back", async () => {
      await sleep(1800);
      same(told(), [], "said about a command in plain sight");
      await a.type("sleep 3; echo all of it");
      await sleep(400);
      await away(true);
      await until(() => told().length === 1, "a notification");
      const [n] = told();
      same([n.title, n.body], ["sleep 3 is done", "On lab, after 3 s."], "what it says");
      await a.nav("Keys");
      await page.evaluate((about) => window.emit("notified", about), n.about);
      await terminal("all of it");
      await a.type("true");
      await sleep(700);
      same(told().length, 1, "notes about a short command");
    });
    await step("with Patchbay in front it is a line in the window", async () => {
      await away(false);
      await a.type("sleep 3");
      await sleep(300);
      await a.nav("Keys");
      await page.getByText("sleep 3 is done").waitFor();
      same(told().length, 1, "system notifications");
      await a.button("Show").click();
      await terminal("sleep 3");
    });
    await step("a program can say something itself", async () => {
      await away(true);
      await a.type("printf '\\033]9;Model saved\\007'");
      await until(() => told().length === 2, "a notification");
      same([told()[1].title, told()[1].body], ["lab says", "Model saved"], "what it says");
      await away(false);
    });
    await step("a command is announced however short it is, if asked", async () => {
      await a.engine("save_settings", { ...a.db().settings, tellAfter: 0 });
      await page.evaluate(() => window.emit("changed"));
      await a.type("sleep 2");
      await sleep(300);
      await page.locator(".term:visible").click({ button: "right" });
      await page.getByRole("menuitemradio", { name: "Tell me when sleep 2 is done" }).click();
      await away(true);
      await until(() => told().length === 3, "a notification");
      await away(false);
    });
    await step("a server is watched for a free GPU, a full disk and the end of a program", async () => {
      inside(`printf '  4242       1   7300 98.5 python train.py --lr 0.1\\n' > programs; echo 40 > disk`);
      await a.nav("Hosts");
      await a.name("dgx").click();
      await a.button("Status", panel).click();
      await page.getByText("python train.py", { exact: true }).waitFor();
      for (const n of ["Tell me when python train.py ends", "Tell me when a GPU is free", "Tell me when a disk is nearly full"]) await a.button(n).click();
      await a.shot("telling-status");
      await a.dark("telling-status-dark");
      await sleep(2500);
      await away(true);
      inside("rm programs; touch programs gpu-free; echo 99 > disk");
      await until(() => told().length === 6, "three notifications", 20_000);
      const said = told().slice(3).map((n) => `${n.title}: ${n.body}`).sort();
      same(said, [
        "A disk on dgx is nearly full: /data has 20 GB left of 2.0 TB.",
        "GPU 0 on dgx is free: H100 80GB HBM3 with 80 GB of memory. Nothing has used it for a minute.",
        "python train.py has ended: On dgx, after 2 h 2 min.",
      ], "what they say");
      await away(false);
      inside("rm -f gpu-free disk programs");
    });
    await step("watching goes on when the page is closed, and stops when told", async () => {
      await page.keyboard.press("Meta+w");
      await a.nav("Hosts");
      await panel.getByText("a full disk").waitFor();
      await a.shot("telling-host");
      await a.button("Stop", panel).click();
      await until(async () => !(await panel.getByText("a full disk").count()), "it is gone");
    });
    await step("settings say when to tell, and what to do if macOS does not allow it", async () => {
      await settings(a, "Notifications");
      await panel.getByText("5 min", { exact: true }).click();
      await until(() => a.db().settings.tellAfter === 300, "saved");
      await a.button("Show me one").click();
      await until(() => told().length === 7, "an example");
      await a.shot("settings-notifications");
      a.write("notifications", "off");
      await page.evaluate(() => dispatchEvent(new Event("focus")));
      await a.button("Open System Settings").click();
      await until(() => a.has("opened-url") && a.file("opened-url").includes("notification settings"), "opened");
    });
    return a;
  },

  async certificates(step) {
    const home = scratch({ config: CONFIG.replaceAll("2201", "2207") });
    copyFileSync(join(root, "e2e/.run/certs/lab_ecdsa-cert.pub"), join(home, ".ssh/lab_ecdsa-cert.pub"));
    copyFileSync(join(root, "e2e/.run/certs/old_pem-cert.pub"), join(home, ".ssh/old_pem-cert.pub"));
    const a = await app(browser, base, "certificates", { home });
    const { page } = a;
    const ca = readFileSync(join(root, "e2e/.run/keys/ca.pub"), "utf8").trim();
    await step("an authority is trusted once, and then vouches for its servers", async () => {
      await settings(a, "Authorities");
      await a.button("Trust an authority").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Servers").fill("127.0.0.*");
      await d.getByLabel("Public key of the authority").fill("not a key");
      await d.getByRole("button", { name: "Trust it" }).click();
      await d.getByText("That is not a public key.").waitFor();
      await d.getByLabel("Public key of the authority").fill(ca);
      await d.getByRole("button", { name: "Trust it" }).click();
      await a.button("Stop trusting the test authority").waitFor();
      ok(a.file(".ssh/known_hosts").startsWith("@cert-authority 127.0.0.* ssh-ed25519 "), "written where ssh reads it");
      await page.getByText("the test authority").scrollIntoViewIfNeeded();
      await a.shot("settings-authorities");
      await openHost(a, "dgx-h100");
      await a.state("Connected");
      ok((await page.locator(".foot-tech").getAttribute("title")).includes("Vouched for by: SHA256:"), "says who vouches");
    });
    await step("a key shows its certificate, and says when it has expired", async () => {
      await a.nav("Keys");
      await a.name("lab_ecdsa").click();
      await page.getByText("lab_ecdsa for somebody-else, for somebody-else.").waitFor();
      await a.name("old_pem").click();
      await page.getByText("Expired on 1 February 2020").waitFor();
    });
    await step("trust can be taken back", async () => {
      await settings(a, "Authorities");
      await a.button("Stop trusting the test authority").click();
      await page.getByRole("dialog").getByRole("button", { name: "Stop trusting it" }).click();
      await until(async () => !(await a.button("Stop trusting the test authority").count()), "gone");
      ok(!a.file(".ssh/known_hosts").includes("cert-authority"), "gone from the file");
    });
    return a;
  },

  async looks(step) {
    const a = await app(browser, base, "looks");
    const { page } = a;
    const VIEWS = ["Hosts", "Keys", "Access", "Ports", "Commands", "Settings", "the session"];
    const see = (view) => (view === "the session" ? tab(a, "lab").click() : a.nav(view));
    const css = (sel, what) => page.locator(sel).first().evaluate((e, w) => getComputedStyle(e)[w], what);
    const root = () => page.evaluate(() => Math.round(Number.parseFloat(getComputedStyle(document.documentElement).fontSize) * 10) / 10);
    await step("the cursor after a name is a line until its host is connected, then a block in the same colour", async () => {
      const cursor = (n) => a.name(n).locator(".cursor").evaluate((e) => [e.className, getComputedStyle(e, "::before").backgroundColor]);
      const [before, colour] = await cursor("lab");
      same(before, "cursor cursor-idle", "waiting");
      await openHost(a, "lab");
      await page.locator(".cover .cursor-busy").first().waitFor();
      await trust(a);
      await a.state("Connected");
      await a.nav("Hosts");
      same(await cursor("lab"), ["cursor cursor-live", colour], "connected");
      same(await page.locator(".name .cursor-live").count(), 1, "blocks");
      const all = await page.locator(".name .cursor").evaluateAll((x) => x.map((e) => getComputedStyle(e, "::before").backgroundColor));
      same(new Set(all).size, 3, "colours, one for each key");
    });
    await step("the last lines of a connected terminal are shown beside its name, as they arrive", async () => {
      await tab(a, "lab").click();
      await a.type("clear; for i in 1 2 3 4 5 6 7 8 9; do echo line $i of nine; sleep 0.3; done");
      await a.nav("Hosts");
      await page.locator(".peek", { hasText: "line 4 of nine" }).waitFor();
      await page.locator(".peek", { hasText: "line 9 of nine" }).waitFor();
      ok(!(await page.locator(".peek").innerText()).includes("line 1 of"), "only the last ones");
      const [peek, panel] = [await page.locator(".peek").boundingBox(), await page.locator(".panel").boundingBox()];
      ok(peek.x + peek.width <= panel.x + panel.width + 1, "inside the panel");
      await page.locator(".peek").click();
      await a.state("Connected");
    });
    await step("nothing moves by itself when less motion is asked for", async () => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await openHost(a, "vault");
      await page.locator(".cover").waitFor();
      same(await page.evaluate(() => document.getAnimations().filter((x) => x.playState === "running" && (x.effect.getComputedTiming().duration > 1)).map((x) => x.animationName ?? "glide")), [], "running animations");
      await page.keyboard.press("Meta+w");
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await until(async () => (await page.getByRole("tab").count()) === 1, "closed");
      await sleep(200);
      await a.type("echo keyboard-$((3*3))");
      await a.sees("keyboard-9");
    });
    await step("the interface grows with its own text size, and the terminal with its own", async () => {
      await a.nav("Hosts");
      same(await root(), 16, "size to begin with");
      await page.keyboard.press("Meta+=");
      await until(async () => (await root()) === 17.6, "110%");
      same(Number.parseFloat(await css("body", "fontSize")).toFixed(1), "15.4", "words");
      same(a.db().settings.terminal.fontSize, 13, "the terminal's size");
      await tab(a, "lab").click();
      // The same command twice within 80 ms counts as one, because the menu bar sees the keys too.
      await sleep(100);
      await page.keyboard.press("Meta+=");
      await until(() => a.db().settings.terminal.fontSize === 14, "the terminal grew");
      same(await root(), 17.6, "the interface did not");
      await settings(a, "Appearance");
      await a.button("Larger text").click();
      await page.getByText("120%", { exact: true }).waitFor();
      await page.keyboard.press("Meta+0");
      await until(async () => (await root()) === 16, "back to 100%");
      await until(() => a.db().settings.interfaceSize === 100, "saved size");
    });
    await step("nothing is cut off or pushed out at the largest size, or in the smallest window", async () => {
      const wide = [];
      for (const [size, width, height] of [[160, 1180, 760], [130, 820, 520], [80, 820, 520]]) {
        await page.setViewportSize({ width, height });
        await settings(a, "Appearance");
        for (let tries = 0, now = await root(); now !== (16 * size) / 100; now = await root()) {
          if (++tries > 9) throw new Error(`the size stays at ${now}`);
          await a.button(now < (16 * size) / 100 ? "Larger text" : "Smaller text").click();
          await until(async () => (await root()) !== now, "another size");
        }
        for (const view of VIEWS) {
          await see(view);
          await sleep(60);
          const out = await page.evaluate(() => {
            const edge = document.querySelector("main").getBoundingClientRect().right;
            return [...document.querySelectorAll(":is(main, .bar) :is(button, input, h1, h2, select)")].filter((e) => e.checkVisibility({ visibilityProperty: true }) && !e.closest(".segmented, .choices, .check") && e.getBoundingClientRect().right > edge + 1).map((e) => e.getAttribute("aria-label") || e.textContent.trim().slice(0, 30));
          });
          // A name keeps its cursor: long ones are shortened, never pushed out.
          out.push(...(await page.evaluate(() => {
            const list = document.querySelector(".names")?.getBoundingClientRect();
            return [...document.querySelectorAll(".name-text .cursor")].filter((e) => e.checkVisibility() && e.getBoundingClientRect().right > list.right + 1).map((e) => `cursor of ${e.parentElement.textContent}`);
          })));
          if (out.length) wide.push(`${size}% ${width}px ${view}: ${out.join(", ")}`);
        }
        await a.nav("Hosts");
        await a.shot(`looks-${size}`);
      }
      same(wide, [], "controls outside the window");
      await page.setViewportSize({ width: 1180, height: 760 });
      await page.keyboard.press("Escape");
      await a.nav("Hosts");
      await page.keyboard.press("Meta+0");
      await until(async () => (await root()) === 16, "back to 100%");
    });
    await step("everything can be read, light and dark", async () => {
      const poor = [];
      for (const colorScheme of ["light", "dark"]) {
        await page.emulateMedia({ colorScheme });
        for (const view of VIEWS) {
          await see(view);
          await page.mouse.move(4, 400);
          await sleep(240);
          for (const x of await page.evaluate(contrasts)) poor.push(`${colorScheme} ${view}: ${x}`);
        }
      }
      same([...new Set(poor)], [], "hard to read");
    });
    return a;
  },
  async protection(step) {
    const a = await app(browser, base, "protection", { theme: "dark" });
    const { page } = a;
    const PASS = "a long backup phrase";
    await settings(a, "Protection");
    await step("Touch ID and local terminals are agreed to outside the page", async () => {
      await page.getByText("Ask for Touch ID before").click();
      await until(() => a.db().settings.touchId, "on");
      ok(a.file("asked").startsWith("Touch ID"), "the system asked");
      a.write("say-no", "");
      await page.getByText("Ask for Touch ID before").click();
      await page.getByText("You were not recognised").waitFor();
      ok(a.db().settings.touchId, "still on");
      same(await page.getByRole("checkbox", { name: /Touch ID/ }).isChecked(), true, "and shown as on");
      execFileSync("rm", [join(a.home, "say-no")]);
      await page.getByText("Allow terminals on this Mac").click();
      await until(() => a.db().settings.localTerminal, "allowed");
      // The page cannot switch it by saving settings.
      await a.engine("save_settings", { ...a.db().settings, touchId: false });
      ok(a.db().settings.touchId, "not by the back door");
    });
    await step("terminal colours change at once", async () => {
      await settings(a, "Terminal");
      await page.getByLabel("Colours", { exact: true }).selectOption({ label: "Gruvbox" });
      await until(async () => (await page.locator(".sample").evaluate((e) => getComputedStyle(e).backgroundColor)) === "rgb(40, 40, 40)", "the sample in Gruvbox");
      await until(() => a.db().settings.terminal.palette === "gruvbox", "saved");
      await a.shot("settings-gruvbox");
    });
    await step("it asks once whether to look every day, and a new version stays in sight at the top", async () => {
      await a.nav("Hosts");
      same(await page.getByText("Tell you when a new version").count(), 0, "questions before the welcome is read");
      await a.button("Dismiss", page.locator(".notices")).click();
      await page.getByText("Tell you when a new version of Patchbay is out?").waitFor();
      a.write("release", "https://github.com/ips610/patchbay/releases/tag/v99.0.0");
      await a.shot("updates-ask");
      await a.button("Yes, tell me").click();
      await page.getByText("Patchbay 99.0.0 is out.").waitFor();
      await until(() => a.db().settings.updates === "on", "saved");
      await page.reload();
      await a.button("Update to 99.0.0").waitFor();
      same(await page.getByText("Tell you when a new version").count(), 0, "asked again");
      await a.shot("updates-bar");
      await a.button("Update to 99.0.0").click();
      await page.getByText("Version 99.0.0 is out.").waitFor();
      await page.getByText("Look once a day and tell me").click();
      await until(() => a.db().settings.updates === "off", "switched off");
      execFileSync("rm", [join(a.home, "release")]);
    });
    await step("otherwise it looks for a new version only on request", async () => {
      await page.reload();
      await a.nav("Hosts");
      same(await page.getByRole("button", { name: /^Update to/ }).count(), 0, "looked by itself");
      await settings(a, "Updates");
      await a.button("Look for a new version").click();
      await page.getByText("GitHub could not be reached.").waitFor();
      a.write("release", "https://github.com/ips610/patchbay/releases");
      await a.button("Look for a new version").click();
      await page.getByText("There is no newer one.").waitFor();
      a.write("release", "https://github.com/ips610/patchbay/releases/tag/v99.0.0");
      await a.button("Look for a new version").click();
      await page.getByText("Version 99.0.0 is out.").waitFor();
      await a.button("See what is new").click();
      await until(() => a.has("opened-url"), "release page");
      await a.button("Update now").click();
      await until(() => a.has("updated-to"), "the update");
      same(a.file("updated-to"), "99.0.0", "version");
    });
    await step("an encrypted backup comes back on another computer", async () => {
      await settings(a, "Backup");
      await a.button("Make a backup").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Passphrase", { exact: true }).fill("short");
      await d.getByLabel("Repeat passphrase").fill("short");
      ok(await d.getByRole("button", { name: "Choose where to save" }).isDisabled(), "too short");
      await d.getByLabel("Passphrase", { exact: true }).fill(PASS);
      await d.getByLabel("Repeat passphrase").fill(PASS);
      await d.getByRole("button", { name: "Choose where to save" }).click();
      await page.getByText("Saved Patchbay backup.patchbay.").waitFor({ timeout: 15000 });
      const made = readFileSync(join(a.home, "exports/Patchbay backup.patchbay"));
      ok(!made.includes("dgx-h100"), "it cannot be read");
      const b = await app(browser, base, "protection-2", { home: scratch({ config: null, keys: ["id_ed25519"] }) });
      writeFileSync(join(b.home, "restore.patchbay"), made);
      b.write("pick-backup", join(b.home, "restore.patchbay"));
      await settings(b, "Backup");
      await b.button("Restore from a backup").click();
      const e = b.page.getByRole("dialog");
      await e.getByLabel("Passphrase of the backup").fill("not the phrase");
      await e.getByRole("button", { name: "Restore", exact: true }).click();
      await e.locator(".field-bad").waitFor({ timeout: 15000 });
      await e.getByLabel("Passphrase of the backup").fill(PASS);
      await e.getByRole("button", { name: "Restore", exact: true }).click();
      await e.getByText("Added 4 hosts").waitFor({ timeout: 15000 });
      ok((await e.innerText()).includes("team_rsa"), "missing keys are named");
      await b.shot("backup-restored");
      same(b.db().hosts.length, 4, "hosts");
    });
    await step("a proxy command waits for a yes, and keeps programs in tmux", async () => {
      await editHost(a, "lab");
      const d = page.getByRole("dialog");
      await d.getByRole("button", { name: "Advanced" }).click();
      await d.getByLabel("Proxy command").fill("nc %h %p");
      await d.getByText("Keep programs running when I disconnect").click();
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await d.waitFor({ state: "detached" });
      a.write("say-no", "");
      await openHost(a, "lab");
      await page.getByText("The proxy command was not allowed to run.").waitFor();
      ok(a.file("asked").includes("nc %h %p"), "the exact command is shown");
      execFileSync("rm", [join(a.home, "say-no")]);
      await a.button("Try again").click();
      await trust(a);
      await a.state("Connected");
      await a.type("tmux display -p 'in-#S'; echo ok-$((4+4))");
      await a.sees("in-patchbay");
      await a.button("Disconnect").click();
      await page.locator(".ended").waitFor();
      await a.button("Reconnect", page.locator(".pane:not(.pane-off)")).click();
      await a.state("Connected");
      await a.sees("ok-8");
      await a.type("tmux kill-session");
      await settings(a, "Protection");
      await page.locator(".approved", { hasText: "nc %h %p" }).waitFor();
      await page.getByRole("button", { name: /^Ask again before/ }).click();
      await page.locator(".approved").waitFor({ state: "detached" });
    });
    return a;
  },

  async empty(step) {
    const a = await app(browser, base, "empty", { home: scratch({ config: null, keys: [] }) });
    await step("a computer with no keys and no config gets directions, not blank pages", async () => {
      await a.page.getByText("No hosts yet").waitFor();
      await a.shot("empty-hosts");
      await a.nav("Keys");
      await a.page.getByText("No keys yet").waitFor();
      await a.nav("Ports");
      await a.page.getByText("Add a host first.").waitFor();
      await a.nav("Commands");
      await a.page.getByText("No saved commands").waitFor();
      await settings(a, "SSH config");
      await a.page.getByText("There is no config file yet").waitFor();
    });
    return a;
  },
};

await Promise.all(
  Object.entries(scenarios)
    .filter(([n]) => !only.length || only.includes(n))
    .map(async ([name, scenario]) => {
      let failed = false;
      let a;
      const t0 = Date.now();
      const step = async (what, f) => {
        if (failed) return results.push({ name, what, state: "skipped" });
        try {
          await f();
          results.push({ name, what, state: "passed" });
        } catch (e) {
          failed = true;
          const mine = apps.get(name);
          const trouble = mine?.log.filter((l) => /PAGE ERROR|console error|panicked/.test(l)).join("\n") ?? "";
          results.push({ name, what, state: "FAILED", why: [e.message, trouble].filter(Boolean).join("\n") });
          await mine?.page.screenshot({ path: join(shots, `fail-${name}.png`) }).catch(() => {});
        }
      };
      try {
        a = await scenario(step);
        await step("no secret on the page, in the data file or in any log", async () => {
          const everywhere = [await a.page.content(), a.file("data/patchbay.json"), a.has("clipboard") ? a.file("clipboard") : "", a.log.join("\n")].join("\n");
          for (const s of [PASSWORD, PASSPHRASE, "PRIVATE KEY", "a long secret", "not it"]) ok(!everywhere.includes(s), `found "${s}"`);
        });
        await step("no errors in the page", async () => {
          const bad = a.log.filter((l) => /PAGE ERROR|console error|Refused to|panicked/.test(l));
          same(bad, [], "errors");
        });
      } catch (e) {
        results.push({ name, what: "scenario", state: "FAILED", why: e.message });
      }
      results.push({ name, what: `took ${((Date.now() - t0) / 1000).toFixed(1)} s`, state: "time" });
    }),
);
for (const n of Object.keys(scenarios)) {
  const mine = results.filter((r) => r.name === n);
  if (!mine.length) continue;
  console.log(`\n${n} (${mine.at(-1).what})`);
  for (const r of mine.filter((r) => r.state !== "time")) console.log(`  ${r.state === "passed" ? "ok  " : r.state} ${r.what}${r.why ? `\n       ${r.why.replaceAll("\n", "\n       ").slice(0, 1500)}` : ""}`);
}
const n = (s) => results.filter((r) => r.state === s).length;
console.log(`\n${n("passed")} passed, ${n("FAILED")} failed, ${n("skipped")} skipped`);
await browser.close();
await cleanup();
server.close();
process.exit(n("FAILED") ? 1 : 0);
