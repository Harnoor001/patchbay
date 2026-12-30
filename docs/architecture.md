# How it is built

```
src/                   React interface, xterm.js terminals
src-tauri/             Window, menu bar, dialogs, share sheet. A thin shell.
crates/patchbay-core/  Everything that matters: SSH, keys, config, storage, saved passwords
crates/patchbay-bridge/  Test only. Lets a headless browser drive the real engine
e2e/                   Test server and interface tests
```

- **SSH is built in.** The engine speaks the protocol itself with `russh` and never starts `ssh`, except to open another terminal app, described below.
- **One sign-in serves everything.** Terminals, files, ports, status and commands on the same host and profile share a connection. Each is a session with a purpose (`session/`), so stopping one leaves the others alone.
- **Servers need nothing installed.** Files use SFTP. Status comes from one small `sh` loop that reads `/proc`, `df` and `nvidia-smi`, and ends as soon as Patchbay stops asking. Containers go through the server's own `docker` or `podman`.
- **The interface has no powers.** It sends named requests (`rpc.rs`) and gets data back. File choices happen in system dialogs opened by the engine, so the interface can never name a path to read. Anything that runs on your computer or unlocks a saved secret is agreed to in a system dialog as well.
- **One data file**: `~/Library/Application Support/app.patchbay.desktop/patchbay.json` on macOS and `%LOCALAPPDATA%\app.patchbay.desktop\patchbay.json` on Windows, readable only by you and replaced in one step so a crash cannot leave half a file.
- **Output is metered.** The interface reports what it has drawn. If a server sends faster than that, the engine stops reading until the screen catches up.
- **Tabs are groups of panes.** `src/lib/layout.ts` decides where each one goes, without knowing what is in it.
- **Terminals live outside React** in `src/terminal/sessions.ts`, so switching pages never disturbs one.

## Opening another terminal

The engine writes a small ssh config, readable only by you. On macOS it adds a `.command` file and asks the system to open that in the chosen app. On Windows it starts Windows Terminal, PowerShell or Command Prompt with the `ssh` that comes with Windows and the name of that config, and no value from a host ever reaches a command line. Every value in it has been checked and quoted. Host keys are checked against the same `known_hosts`. Saved passwords are not passed on, because there is no safe way to do it.

## macOS and Windows

There is one codebase, and the system is asked about in few places:

| What | macOS | Windows | Where |
|---|---|---|---|
| "Readable only by you" | File mode `0600` | An access list with you, administrators and the system | `files.rs`, `acl.rs` |
| Saved passwords | Keychain | Credential Manager, kept on this computer only | `secrets.rs` |
| SSH agent | `SSH_AUTH_SOCK` | The OpenSSH service's pipe, or `SSH_AUTH_SOCK` when it names a pipe | `agent.rs` |
| Terminal on this computer | Your login shell | PowerShell | `session/local.rs` |
| Proxy commands | `/bin/sh` | `cmd.exe`, in a job so that all it started ends with it | `session/connect.rs`, `job.rs` |
| Windows from a server (X11) | XQuartz, through its socket | An X server such as VcXsrv, through its local port. The first display is tried when `DISPLAY` is not set | `session/x11.rs` |
| Serial ports | `/dev/cu.…` | `COM1` to `COM256`. Typing waits up to 15 ms, because a port there does one thing at a time | `session/serial.rs`, `validate.rs` |
| Asking the owner | Touch ID or login password | Windows Hello: face, fingerprint or PIN | `platform.rs`, `win.rs` |
| Editing a server's file | The default text editor | The app for `.txt` files. Opened by its own type, a script would run | `platform.rs`, `win.rs` |
| New versions | "Update now" replaces the app | Shown on GitHub | `updates.rs`, `platform.rs` |
| Other terminals | `.command` file | Started directly | `external.rs`, `platform.rs` |
| Menu bar | Yes | No. It would sit in the window and take Ctrl keys from the shell | `src-tauri/src/lib.rs` |
| Words and shortcuts | ⌘ | Ctrl+Shift | `src/lib/platform.ts` |

The interface runs in WebKit on macOS and in WebView2, which is Chromium, on Windows. `.github/workflows/windows.yml` tests the engine on Windows and builds the installer.
