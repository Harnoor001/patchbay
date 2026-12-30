# How it is built

```
src/                   React interface, xterm.js terminals
src-tauri/             Window, menu bar, dialogs, share sheet. A thin shell.
crates/patchbay-core/  Everything that matters: SSH, keys, config, storage, Keychain
crates/patchbay-bridge/  Test only. Lets a headless browser drive the real engine
e2e/                   Test server and interface tests
```

- **SSH is built in.** The engine speaks the protocol itself with `russh` and never starts `ssh`, except to open another terminal app, described below.
- **One sign-in serves everything.** Terminals, files, ports, status and commands on the same host and profile share a connection. Each is a session with a purpose (`session/`), so stopping one leaves the others alone.
- **Servers need nothing installed.** Files use SFTP. Status comes from one small `sh` loop that reads `/proc`, `df` and `nvidia-smi`, and ends as soon as Patchbay stops asking. Containers go through the server's own `docker` or `podman`.
- **The interface has no powers.** It sends named requests (`rpc.rs`) and gets data back. File choices happen in system dialogs opened by the engine, so the interface can never name a path to read. Anything that runs on the Mac or unlocks a saved secret is agreed to in a system dialog as well.
- **One data file**: `~/Library/Application Support/app.patchbay.desktop/patchbay.json`, readable only by you and replaced in one step so a crash cannot leave half a file.
- **Output is metered.** The interface reports what it has drawn. If a server sends faster than that, the engine stops reading until the screen catches up.
- **Tabs are groups of panes.** `src/lib/layout.ts` decides where each one goes, without knowing what is in it.
- **Terminals live outside React** in `src/terminal/sessions.ts`, so switching pages never disturbs one.

## Opening another terminal

The engine writes a small ssh config and a `.command` file, both readable only by you, and asks macOS to open that file in the chosen app. Every value in it has been checked and quoted. Host keys are checked against the same `known_hosts`. Saved passwords are not passed on, because there is no safe way to do it.
