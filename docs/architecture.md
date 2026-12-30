# How it is built

```
src/                   React interface, xterm.js terminals
src-tauri/             Window, menu bar, dialogs, share sheet. A thin shell.
crates/patchbay-core/  Everything that matters: SSH, keys, config, storage, Keychain
crates/patchbay-bridge/  Test only. Lets a headless browser drive the real engine
e2e/                   Test server and interface tests
```

- **SSH is built in.** The engine speaks the protocol itself with `russh`. It never starts `ssh` or builds a shell command. The one exception is opening another terminal app, described below.
- **The interface has no powers.** It sends named requests (`rpc.rs`) and gets data back. File choices happen in system dialogs opened by the engine, so the interface can never name a path to read.
- **One data file**: `~/Library/Application Support/app.patchbay.desktop/patchbay.json`, readable only by you and replaced in one step so a crash cannot leave half a file.
- **Output is metered.** The interface reports what it has drawn. If a server sends faster than that, the engine stops reading until the screen catches up.
- **Terminals live outside React** in `src/terminal/sessions.ts`, so switching pages never disturbs one.

## Opening another terminal

The engine writes a small ssh config and a `.command` file, both readable only by you, and asks macOS to open that file in the chosen app. Every value in it has been checked and quoted. Host keys are checked against the same `known_hosts`. Saved passwords are not passed on, because there is no safe way to do it.
