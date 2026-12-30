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
      await a.type("kill -9 $PPID");
      await page.locator(".pane:not(.pane-off) .ended").waitFor();
      await a.button("Reconnect", page.locator(".pane:not(.pane-off)")).click();
      await a.state("Connected");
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
