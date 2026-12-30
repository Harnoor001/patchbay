import { readFileSync, writeFileSync, copyFileSync, chmodSync, statSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { CONFIG, PASSPHRASE, PASSWORD, app, apps, build, cleanup, launch, ok, root, same, scratch, serve, shots, sleep, until } from "./harness.mjs";

const only = process.argv.slice(2);
execFileSync("cargo", ["build", "-q", "-p", "patchbay-bridge"], { cwd: root, stdio: "inherit" });
build();
const server = await serve();
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await launch();
const results = [];

const trust = (a) => a.button("Trust and connect").click();
const openHost = async (a, name) => {
  await a.nav("Hosts");
  await a.button(`Connect to ${name}`).click();
};
const tab = (a, name) => a.page.getByRole("tab", { name: new RegExp(name) });

/** Runs in the page: words with less than 4.5:1 against what is behind them, 3:1 when large, and cords with less than 3:1. */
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
    if (e.closest(".xterm, .swatch, .toasts, svg, .sample, :disabled, .cord.dim") || !e.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
    if (![...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim())) continue;
    const s = getComputedStyle(e);
    const under = behind(e);
    const got = ratio(over(rgba(s.color), under), under);
    const size = Number.parseFloat(s.fontSize);
    const least = size >= 24 || (size >= 18.6 && s.fontWeight >= 660) ? 3 : 4.5;
    if (got < least) out.push(`"${e.textContent.trim().slice(0, 24)}" ${got.toFixed(2)}`);
  }
  for (const e of document.querySelectorAll(".bay .cable-body")) {
    const got = ratio(rgba(getComputedStyle(e).stroke), behind(e.closest(".bay")));
    if (got < 3) out.push(`cord ${getComputedStyle(e).color} ${got.toFixed(2)}`);
  }
  return out;
};

const scenarios = {
  async keys(step) {
    const a = await app(browser, base, "keys");
    const { page } = a;
    await step("first run finds keys and imports ~/.ssh/config", async () => {
      await page.getByText("Found 7 keys on this computer and brought in 4 hosts").waitFor();
      same(await page.locator(".bay-host").count(), 4, "hosts on the bay");
      same(await page.locator(".cord").count(), 4, "cords");
      await a.shot("overview-first-run");
    });
    await step("dragging a key to a host assigns it, and Undo puts it back", async () => {
      const plug = await a.button("Use lab_ecdsa for a host").boundingBox();
      const host = await page.locator(".bay-host", { hasText: "dgx-h100" }).boundingBox();
      await page.mouse.move(plug.x + 15, plug.y + 15);
      await page.mouse.down();
      await page.mouse.move(host.x + 100, host.y + 20, { steps: 8 });
      await page.locator(".bay-host.target").waitFor();
      await a.shot("overview-dragging");
      await page.mouse.up();
      await page.getByRole("menuitem", { name: "Put it on the server, then use it" }).waitFor();
      same(await page.locator(".cord-end").count(), 1, "the cord waits in the socket");
      await a.shot("overview-dropped");
      await page.getByRole("menuitem", { name: /^Use it/ }).click();
      await page.getByText("dgx-h100 now uses lab_ecdsa.").waitFor();
      const key = () => a.db().hosts.find((h) => h.name === "dgx-h100").profiles[0].keyId;
      const after = key();
      await a.button("Undo").click();
      await until(() => key() !== after, "undo saved");
    });
    await step("dropping a cord on nothing changes nothing", async () => {
      const before = JSON.stringify(a.db().hosts);
      const plug = await a.button("Use lab_ecdsa for a host").boundingBox();
      await page.mouse.move(plug.x + 15, plug.y + 15);
      await page.mouse.down();
      await page.mouse.move(plug.x + 60, plug.y + 160, { steps: 5 });
      await page.mouse.up();
      await until(async () => (await page.locator(".cord-end").count()) === 0, "the cord springs back");
      same(await page.locator(".menu").count(), 0, "menus opened by the drag");
      same(JSON.stringify(a.db().hosts), before, "hosts");
    });
    await step("the plug also works without dragging", async () => {
      await a.button("Use lab_ecdsa for a host").focus();
      await page.keyboard.press("Enter");
      await page.getByRole("menuitemradio", { name: "vault" }).click();
      await page.getByText("vault now uses lab_ecdsa.").waitFor();
      await a.button("Undo").click();
    });
    await a.nav("SSH keys");
    await step("a key shows its type, fingerprint and public half only", async () => {
      await page.locator(".key-list button", { hasText: "team_rsa" }).click();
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
      await page.getByLabel("Key name").fill("Lab H100");
      await page.locator(".description-input").fill("Research GPU server");
      await page.locator(".description-input").press("Enter");
      await page.locator(".key-list button", { hasText: "Lab H100" }).waitFor();
      await page.getByText("With description").click();
      await page.locator(".public-text", { hasText: "Research GPU server" }).waitFor();
      await a.button("Copy public key").click();
      await until(() => a.file("clipboard").includes("Research GPU server"), "block copied");
      ok(a.file("clipboard").includes(a.file(".ssh/team_rsa.pub").trim()), "the block holds the key itself");
    });
    await step("removing a key keeps its files, and it can come back", async () => {
      await page.getByText("first choose another key for lab").waitFor();
      same(await a.button("Remove from Patchbay").count(), 0, "a key in use cannot be removed");
      await page.locator(".key-list button", { hasText: "stranger" }).click();
      await a.button("Remove from Patchbay").click();
      await page.getByText("The key files stay where they are").waitFor();
      await page.getByRole("dialog").getByRole("button", { name: "Remove from Patchbay" }).click();
      await page.locator(".key-list button", { hasText: "stranger" }).waitFor({ state: "detached" });
      ok(a.has(".ssh/stranger") && a.has(".ssh/stranger.pub"), "files are still there");
      await a.nav("Settings");
      await a.button("Bring back").click();
      await a.nav("SSH keys");
      await page.locator(".key-list button", { hasText: "stranger" }).waitFor();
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
      await page.locator(".key-list button", { hasText: "gone" }).getByText("Public half only").waitFor();
      await page.locator(".key-list button", { hasText: "loose" }).click();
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
      await page.locator(".bay-host", { hasText: "dgx-h100" }).locator(".bay-open").click();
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
      await a.button("Show vault").click();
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
      await a.nav("SSH keys");
      await a.button("Copy public key").click();
      await until(() => a.has("clipboard"), "clipboard");
      const copied = a.file("clipboard").trim();
      await a.nav("Active sessions");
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
      await a.button("More for lab").click();
      await page.getByRole("menuitem", { name: "Open in iTerm" }).click();
      await page.getByText("Opened lab in iTerm.").waitFor();
      ok(a.file("opened-in").startsWith("com.googlecode.iterm2 "), "iTerm was asked");
      await a.nav("Settings");
      await page.getByText("Open it in Terminal").click();
      await a.nav("Overview");
      await page.locator(".bay-host", { hasText: "lab" }).locator(".bay-open").click();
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
      await d.getByLabel("Port").focus();
      same(await d.getByLabel("Address").inputValue(), "127.0.0.1", "address from the command");
      same(await d.getByLabel("Port").inputValue(), "2202", "port from the command");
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
      await a.nav("Hosts");
      await a.button("Edit Personal VPS").click();
      const d = page.getByRole("dialog");
      await d.getByRole("button", { name: "Forget" }).click();
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await a.nav("Active sessions");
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
      await d.getByLabel("Port").fill("2");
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
    await a.nav("Hosts");
    await step("workspaces, tags, notes and pinning", async () => {
      await a.button("New workspace").click();
      await page.getByLabel("Workspace name").fill("Research");
      await a.button("Create").click();
      await page.getByRole("heading", { name: "Research" }).waitFor();
      await a.button("Edit dgx-h100").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Name", { exact: true }).fill("DGX H100");
      await d.getByLabel("Description").fill("Research server");
      await d.getByLabel("Tags").fill("gpu,");
      await d.getByLabel("Tags").fill("lab");
      await d.getByLabel("Workspace").selectOption({ label: "Research" });
      await d.getByLabel("Notes").fill("Queue closes at 6 pm");
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await page.getByText("Saved DGX H100.").waitFor();
      const h = a.db().hosts.find((h) => h.name === "DGX H100");
      same([h.tags, h.notes, !!h.workspaceId], [["gpu", "lab"], "Queue closes at 6 pm", true], "saved host");
      await a.button("Pin lab").click();
      await a.button("Unpin lab").waitFor();
    });
    await step("search as you type and filter", async () => {
      const s = page.getByLabel("Search hosts");
      await s.fill("queue 6");
      await until(async () => (await page.locator(".host").count()) === 1, "one match by note");
      await s.fill("team_rsa");
      await until(async () => (await page.locator(".host").count()) === 1, "one match by key");
      await s.fill("nothing like this");
      await page.getByText("No host matches").waitFor();
      await a.button("Clear search and filters").click();
      await a.button("Filter by tag").click();
      await page.getByRole("menuitemradio", { name: "gpu" }).click();
      await until(async () => (await page.locator(".host").count()) === 1, "one match by tag");
      await a.button("Clear").click();
      await a.button("Filter by sign-in").click();
      await page.getByRole("menuitemradio", { name: "Password" }).click();
      await page.getByText("No host matches").waitFor();
      await a.button("Clear search and filters").click();
    });
    await step("change a host's key from the list", async () => {
      await a.button("Sign-in for inner").click();
      await page.getByRole("menuitemradio", { name: "team_rsa" }).click();
      await page.getByText("inner now uses team_rsa.").waitFor();
    });
    await step("two profiles on one host, each with its own way in", async () => {
      await a.button("Edit DGX H100").click();
      const d = page.getByRole("dialog");
      await d.getByRole("button", { name: "Add profile" }).click();
      await d.getByLabel("Profile name").fill("Through lab");
      await d.getByRole("button", { name: "Add a jump host" }).click();
      await page.getByRole("menuitem", { name: /^lab/ }).click();
      await d.getByLabel("Address").fill("127.0.0.1");
      await d.getByLabel("Port").fill("2299");
      await d.getByRole("button", { name: "Save", exact: true }).click();
      await until(() => a.db().hosts.find((h) => h.name === "DGX H100").profiles.length === 2, "two profiles saved");
      const h = a.db().hosts.find((h) => h.name === "DGX H100");
      same([h.profiles.length, h.profiles[0].jumps.length, h.profiles[1].jumps[0].kind], [2, 0, "host"], "profiles");
      await a.button("More for DGX H100").click();
      await page.getByRole("menuitem", { name: "Through lab" }).click();
      await trust(a);
      await page.locator(".prompt", { hasText: "First time" }).waitFor();
      await trust(a);
      await a.state("Connected");
      await a.type("echo $SSH_CONNECTION | cut -d' ' -f4");
      await a.sees("2299");
      await a.nav("Hosts");
    });
    await step("duplicate and delete", async () => {
      await a.button("More for lab").click();
      await page.getByRole("menuitem", { name: "Duplicate" }).click();
      await page.getByText(/^Added lab/).waitFor();
      same(await page.locator(".host").count(), 5, "hosts");
      await page.locator(".host", { hasText: /lab.*copy|copy.*lab|lab 2/i }).getByRole("button", { name: /^More for/ }).click();
      await page.getByRole("menuitem", { name: /^Delete/ }).click();
      await a.button("Delete host").click();
      await until(async () => (await page.locator(".host").count()) === 4, "deleted");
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
      await a.nav("Overview");
      await page.getByText("1 entry in ~/.ssh/config is new or changed.").waitFor();
      await a.button("Review").click();
      await a.button("Import", page.locator(".config li", { hasText: "newbox" })).click();
      await page.getByText("Imported 1 entry.").waitFor();
      ok(a.db().hosts.some((h) => h.name === "newbox"), "imported");
    });
    await step("everything is still there after a restart of the interface", async () => {
      await page.getByText("Dark", { exact: true }).first().click();
      await until(() => a.db().settings.theme === "dark", "theme saved");
      await page.reload();
      await page.locator(".app").waitFor();
      same(await page.evaluate(() => document.documentElement.dataset.theme), "dark", "theme");
      await a.nav("Hosts");
      same(await page.locator(".host").count(), 5, "hosts");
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
      await a.button("Commands", page.locator(".status")).click();
      await page.getByRole("menuitem", { name: /^Save a command/ }).click();
      const d = page.getByRole("dialog");
      await d.getByLabel("Command").fill("echo saved-$((8*8))");
      await d.getByLabel("Name").fill("Sixty-four");
      await d.getByRole("button", { name: "Save" }).click();
      await d.waitFor({ state: "detached" });
      await a.button("Commands", page.locator(".status")).click();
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
      await until(async () => (await a.screen()).trim(), "the shell's prompt");
      await a.type("echo here-$((9*9))");
      await a.sees("here-81");
      same(await page.locator(".status").getByRole("button", { name: "Files" }).count(), 0, "no server tools for this one");
      await page.keyboard.press("Meta+w");
      await page.getByRole("dialog").getByRole("button", { name: "Close", exact: true }).last().click();
    });
    await step("tabs come back next time, and only the one on screen connects", async () => {
      await openHost(a, "lab");
      await trust(a);
      await a.state("Connected");
      await a.nav("Settings");
      await page.getByText("Bring back my tabs when Patchbay opens").click();
      await until(() => a.db().openTabs.length === 3, "tabs remembered");
      await page.reload();
      await page.getByRole("tab").first().waitFor();
      same(await page.getByRole("tab").count(), 3, "tabs");
      await a.state("Connected");
      same(await page.locator(".tab .jack-live").count(), 1, "connected so far");
      await tab(a, "lab").click();
      await a.state("Connected");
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
      await a.button("Files", page.locator(".status")).click();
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
      await a.button("Upload or make a folder", files).click();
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
        await a.button("Upload or make a folder", files).click();
        await page.getByRole("menuitem", { name: /^Upload files/ }).click();
      };
      await upload();
      await page.getByRole("heading", { name: "report.txt is already there" }).waitFor();
      await a.shot("files-conflict");
      await a.button("Keep both").click();
      await file("report (2).txt").waitFor();
      await file("fresh.txt").waitFor();
      await inTerminal("cat report.txt 'report (2).txt'; echo read-$((1+1))");
      await a.sees("theirs\nmine\nread-2");
      a.write("pick-files", join(a.home, "report.txt"));
      await upload();
      await a.button("Replace").click();
      await until(async () => (await page.getByText("Uploaded").count()) > 0, "uploaded");
      await inTerminal("cat report.txt; echo read-$((2+2))");
      await a.sees("mine\nread-4");
    });
    await step("files dropped on the window are uploaded to the folder on screen, and keys are refused", async () => {
      a.write("dropped.txt", "dropped\n");
      await page.evaluate(() => window.emit("dragging", true));
      await page.getByText("Drop to upload to").waitFor();
      await a.shot("files-drop");
      await a.drop(join(a.home, "dropped.txt"));
      await file("dropped.txt").waitFor();
      same(await page.locator(".files-drop").count(), 0, "the target is gone");
      await a.drop(join(a.home, ".ssh/id_ed25519"));
      await page.getByText("Patchbay never sends private keys anywhere").waitFor();
      same(await page.locator(".file", { hasText: "id_ed25519" }).count(), 0, "keys on the server");
      same(await page.getByRole("dialog").count(), 0, "import dialogs");
    });
    await step("download, then show it in the Finder", async () => {
      await file("big.log").click();
      await a.button("Download", files).click();
      await copied("big.log", "In your Downloads folder");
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
      await a.button("Files", page.locator(".status")).click();
      await files.waitFor({ state: "detached" });
    });
    await step("server status and containers", async () => {
      await a.button("Server", page.locator(".status")).click();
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
      await page.locator(".port-state", { hasText: /^Open$/ }).waitFor();
      ok((await get())?.includes("hello from the inside"), "the page from inside the server");
      await a.button("Open in browser").click();
      await until(() => a.has("opened-url"), "browser");
      same(a.file("opened-url").replace(/\/$/, ""), `http://localhost:${mine}`, "address");
      same(await page.locator(".side .count-live").innerText(), "1", "open ports in the sidebar");
      await a.shot("ports-dark");
    });
    await step("it stays open while looking elsewhere, and closes with the switch", async () => {
      await a.nav("Hosts");
      ok(await get(), "still open");
      await a.nav("Ports");
      await page.getByRole("switch").click();
      await until(async () => (await get()) === null, "closed");
    });
    await step("a port that is already taken is said plainly", async () => {
      const { createServer } = await import("node:net");
      const s = createServer().listen(mine, "127.0.0.1");
      await page.getByRole("switch").click();
      await page.locator(".port .bad").waitFor();
      s.close();
      same(await page.getByRole("switch").getAttribute("aria-checked"), "false", "off");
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
      await a.button("Run on hosts", page.locator(".commands")).click();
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
      await a.button("Clear these results").first().click();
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
      await a.nav("SSH keys");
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
      await page.locator(".key-list button", { hasText: `fresh ${mine}` }).click();
      await a.button("Replace this key\u2026").click();
      const d = page.getByRole("dialog");
      await d.getByLabel("New key").selectOption({ label: `second ${mine}` });
      await a.shot("key-replace");
      await d.getByRole("button", { name: "Replace" }).click();
      await d.getByText("Replaced").waitFor();
      await a.shot("key-replaced");
      await d.getByRole("button", { name: "Done" }).click();
      same(keyOf("dgx-h100"), `second ${mine}`, "the host's key");
      await a.nav("Active sessions");
      await a.type(`grep -c '${a.file(`.ssh/fresh_${mine}.pub`).split(" ")[1]}' .ssh/authorized_keys; echo gone-$((1+1))`);
      await a.sees("\n0\ngone-2");
      ok(a.has(`.ssh/fresh_${mine}`), "the old key file is still here");
      // Leave the shared test server as it was.
      await a.type(`grep -vF '${a.file(`.ssh/second_${mine}.pub`).split(" ")[1]}' .ssh/authorized_keys > .ssh/k-${mine} && mv .ssh/k-${mine} .ssh/authorized_keys; echo tidy-$((1+1))`);
      await a.sees("tidy-2");
    });
    await step("a server that refuses is left as it was", async () => {
      await a.nav("Hosts");
      await a.button("Sign-in for lab").click();
      await page.getByRole("menuitemradio", { name: "stranger" }).click();
      await page.getByText("lab now uses stranger.").waitFor();
      await a.button("More for lab").click();
      await page.getByRole("menuitem", { name: /^Put a key on this server/ }).click();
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
      await page.locator(".side-find", { hasText: "Ctrl+Shift+K" }).waitFor();
      await a.shot("windows-overview");
      await a.nav("SSH keys");
      await page.locator(".key-list button", { hasText: "team_rsa" }).click();
      await a.button("Show in File Explorer").waitFor();
      await a.nav("Settings");
      await page.getByText("go to Windows Credential Manager").waitFor();
      same(await page.getByText("Option as the Meta key").count(), 0, "Mac-only settings");
      same(await page.getByLabel("Font", { exact: true }).locator("option", { hasText: "Consolas" }).count(), 1, "Windows fonts");
      await page.getByText("Ask for Windows Hello").waitFor();
      const words = async () => ok(!/Keychain|Finder|Touch ID|\bMac\b|[\u2318\u21e7\u2325]/.test(await page.locator("body").innerText()), "no Mac words");
      await words();
      await a.nav("Ports");
      await words();
      await a.button("New port").first().click();
      await page.getByLabel("Port on this PC").waitFor();
      await words();
      await page.keyboard.press("Escape");
      await a.nav("Hosts");
      await words();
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
      await a.nav("Settings");
      await page.getByText("Ask for Touch ID before").click();
      await until(() => a.db().settings.touchId, "on");
      await a.nav(/^Active sessions/);
      await page.getByText("Typing in all 2 terminals").click();
      await page.locator(".pane:not(.pane-off) .term").first().click();
      await ask("touch");
      await page.keyboard.press("Meta+Enter");
      await a.sees("touch-42");
    });
    await step("the button can be switched off, and the password forgotten", async () => {
      await a.nav("Settings");
      await page.getByText("Offer the saved password when sudo asks for it").click();
      await until(() => a.db().settings.offerPasswords === false, "saved");
      await a.nav(/^Active sessions/);
      await a.type("clear; sudo -k; sudo echo off-$((6*7))");
      await a.sees("password for tester");
      await sleep(300);
      same(await offer.count(), 0, "offers");
      await page.keyboard.press("Control+c");
      await a.nav("Hosts");
      await a.button("Edit dgx-h100").click();
      await page.getByRole("dialog").getByRole("button", { name: "Advanced" }).click();
      await page.getByText("A password is saved in Keychain.").waitFor();
      await a.shot("sudo-host");
      await page.getByRole("dialog").getByRole("button", { name: "Forget" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Save", exact: true }).click();
      await until(() => !profile("dgx-h100").hasSavedPassword, "forgotten");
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
      await a.nav("Settings");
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
      ok((await page.locator(".status-tech").getAttribute("title")).includes("Vouched for by: SHA256:"), "says who vouches");
    });
    await step("a key shows its certificate, and says when it has expired", async () => {
      await a.nav("SSH keys");
      await page.locator(".key-list button", { hasText: "lab_ecdsa" }).click();
      await page.getByText("lab_ecdsa for somebody-else, for somebody-else.").waitFor();
      await page.locator(".key-list button", { hasText: /^old_pem(?!_)/ }).first().click();
      await page.getByText("Expired on 1 February 2020").waitFor();
    });
    await step("trust can be taken back", async () => {
      await a.nav("Settings");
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
    const css = (sel, what) => page.locator(sel).first().evaluate((e, w) => getComputedStyle(e)[w], what);
    const root = () => page.evaluate(() => Math.round(Number.parseFloat(getComputedStyle(document.documentElement).fontSize) * 10) / 10);
    await step("a cable lies loose until its host is connected, then sits in the socket", async () => {
      same(await page.locator(".cord .plug").count(), 4, "loose ends");
      await openHost(a, "lab");
      await trust(a);
      await a.state("Connected");
      await a.nav("Overview");
      await until(async () => (await page.locator(".cord .plug").count()) === 3, "one end is seated");
      same(await page.locator(".cord.live").count(), 1, "bright cables");
    });
    await step("light runs along the cable when the server sends something, and only then", async () => {
      const lights = () => page.locator(".cable-light").evaluateAll((all) => all.filter((e) => e.getAnimations().length).length);
      await sleep(1000);
      same(await lights(), 0, "lights while it is quiet");
      await a.nav("Active sessions");
      await a.type("for i in 1 2 3 4 5 6 7 8 9; do echo line $i; sleep 0.4; done");
      await a.nav("Overview");
      await until(async () => (await lights()) === 1, "a light on the busy cable");
      await until(async () => (await lights()) === 0, "it goes out", 9000);
    });
    await step("cables swing when moved, and come to rest", async () => {
      const shapes = () => page.locator(".cable-body").evaluateAll((all) => all.map((e) => e.getAttribute("d")).join());
      await page.setViewportSize({ width: 1020, height: 760 });
      const seen = new Set();
      for (let i = 0; i < 8; i++) {
        seen.add(await shapes());
        await sleep(30);
      }
      ok(seen.size > 3, `only ${seen.size} shapes`);
      await sleep(1800);
      const rest = await shapes();
      await sleep(200);
      same(await shapes(), rest, "shape at rest");
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.setViewportSize({ width: 1180, height: 760 });
      await sleep(100);
      const still = await shapes();
      await sleep(150);
      same(await shapes(), still, "shape with less motion");
      await page.emulateMedia({ reducedMotion: "no-preference" });
    });
    await step("the interface grows with its own text size, and the terminal with its own", async () => {
      same(await root(), 16, "size to begin with");
      await page.keyboard.press("Meta+=");
      await until(async () => (await root()) === 17.6, "110%");
      same(Number.parseFloat(await css("body", "fontSize")).toFixed(1), "15.4", "words");
      same(a.db().settings.terminal.fontSize, 13, "the terminal's size");
      await a.nav("Active sessions");
      await page.keyboard.press("Meta+=");
      await until(() => a.db().settings.terminal.fontSize === 14, "the terminal grew");
      same(await root(), 17.6, "the interface did not");
      await a.nav("Settings");
      await a.button("Larger text").click();
      await page.getByText("120%", { exact: true }).waitFor();
      await page.keyboard.press("Meta+0");
      await until(async () => (await root()) === 16, "back to 100%");
      same(a.db().settings.interfaceSize, 100, "saved size");
    });
    await step("nothing is cut off or pushed out at the largest size, or in the smallest window", async () => {
      const wide = [];
      for (const [size, width, height] of [[160, 1180, 760], [130, 820, 520], [80, 820, 520]]) {
        await page.setViewportSize({ width, height });
        await a.nav("Settings");
        for (let tries = 0, now = await root(); now !== (16 * size) / 100; now = await root()) {
          if (++tries > 9) throw new Error(`the size stays at ${now}`);
          await a.button(now < (16 * size) / 100 ? "Larger text" : "Smaller text").click();
          await until(async () => (await root()) !== now, "another size");
        }
        for (const view of ["Overview", "Hosts", "SSH keys", "Ports", "Commands", "Settings", "Active sessions"]) {
          await a.nav(view);
          await sleep(60);
          const out = await page.evaluate(() => {
            const edge = document.querySelector("main").getBoundingClientRect().right;
            return [...document.querySelectorAll("main :is(button, input, h1, h2, select)")].filter((e) => e.checkVisibility({ visibilityProperty: true }) && !e.closest(".tabs, .segmented, .choices, .finishes, .check") && e.getBoundingClientRect().right > edge + 1).map((e) => e.getAttribute("aria-label") || e.textContent.trim().slice(0, 30));
          });
          if (out.length) wide.push(`${size}% ${width}px ${view}: ${out.join(", ")}`);
        }
        if (size === 160) {
          await a.nav("Overview");
          await a.shot("looks-largest");
        }
      }
      same(wide, [], "controls outside the window");
      await page.setViewportSize({ width: 1180, height: 760 });
      await page.keyboard.press("Escape");
      await a.nav("Overview");
      await page.keyboard.press("Meta+0");
      await until(async () => (await root()) === 16, "back to 100%");
    });
    await step("every finish can be read, light and dark", async () => {
      const poor = [];
      await a.nav("Settings");
      for (const finish of ["Ultramarine", "Oxblood", "Evergreen", "Graphite"]) {
        await a.nav("Settings");
        await page.locator(".finishes label", { hasText: finish }).click();
        await until(() => a.db().settings.finish === finish.toLowerCase(), "saved finish");
        for (const colorScheme of ["light", "dark"]) {
          await page.emulateMedia({ colorScheme });
          for (const view of ["Settings", "Hosts", "SSH keys", "Overview", "Active sessions"]) {
            await a.nav(view);
            await page.mouse.move(4, 400);
            await sleep(240);
            for (const x of await page.evaluate(contrasts)) poor.push(`${finish} ${colorScheme} ${view}: ${x}`);
          }
          await a.nav("Overview");
          await a.shot(`looks-${finish.toLowerCase()}-${colorScheme}`);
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
    await a.nav("Settings");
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
      await page.getByLabel("Colours", { exact: true }).selectOption({ label: "Gruvbox" });
      await until(async () => (await page.locator(".sample").evaluate((e) => getComputedStyle(e).backgroundColor)) === "rgb(40, 40, 40)", "the sample in Gruvbox");
      await until(() => a.db().settings.terminal.palette === "gruvbox", "saved");
      await a.shot("settings-dark");
    });
    await step("looking for a new version happens only on request", async () => {
      await a.button("Look for a new version").click();
      await page.getByText("GitHub could not be reached.").waitFor();
      a.write("release", "https://github.com/ips610/patchbay/releases");
      await a.button("Look for a new version").click();
      await page.getByText("This is the newest version.").waitFor();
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
      await b.nav("Settings");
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
      await a.nav("Hosts");
      await a.button("Edit lab").click();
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
      await a.nav("Settings");
      await page.locator(".approved", { hasText: "nc %h %p" }).waitFor();
      await page.getByRole("button", { name: /^Ask again before/ }).click();
      await page.locator(".approved").waitFor({ state: "detached" });
    });
    return a;
  },

  async empty(step) {
    const a = await app(browser, base, "empty", { home: scratch({ config: null, keys: [] }) });
    await step("a computer with no keys and no config gets directions, not blank pages", async () => {
      await a.page.getByText("Nothing is plugged in yet").waitFor();
      await a.shot("empty-overview");
      await a.nav("Hosts");
      await a.page.getByText("No hosts yet").waitFor();
      await a.nav("SSH keys");
      await a.page.getByText(/^No keys found in/).waitFor();
      await a.nav("Active sessions");
      await a.page.getByText("No open sessions").waitFor();
      await a.nav("Settings");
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
