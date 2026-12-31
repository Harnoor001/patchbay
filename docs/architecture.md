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
- **Every profile has a protocol**: SSH, FTP, Telnet or a serial port (`session/ftp.rs`, `session/telnet.rs`, `session/serial.rs`). FTP has only files, Telnet and serial ports have only a terminal. Status, commands, ports, databases and access need SSH, so the engine refuses them for the others and the interface does not offer them (`speaksSsh` and `hasFiles` in `src/lib/hosts.ts`). Telnet and FTP reach their server through `session/reach.rs`, which can pass through jump hosts.
- **FTP keeps one connection for lists and up to three for files**, because one connection can do only one thing at a time. If the server allows fewer, they take turns. Lists come in three kinds, for programs, from Unix and from Windows (`session/listing.rs`). A file is uploaded under another name, its size is compared, and only then does it take its place. Many servers want each file to continue the encrypted session of its connection, so TLS 1.2 is tried first, where that works any number of times. In TLS 1.3 it takes a ticket for each, and a connection without tickets is replaced (`session/tls.rs`).
- **Files are lists that can be copied between.** `session/files.rs` copies from one list to another without knowing what is behind them. `session/disk.rs` is where they differ: this computer, SFTP, FTP, or plain commands and the `scp` protocol for servers without SFTP (`session/scp.rs`). To see files as another user, `session/switch.rs` starts the server's own `sftp-server` through `su` or `sudo`. Two lists of one server copy with `cp`, so large files do not travel.
- **Servers need nothing installed.** Files use SFTP or `scp`. Status comes from one small `sh` loop that reads `/proc`, `df` and `nvidia-smi`, and ends as soon as Patchbay stops asking. Containers go through the server's own `docker` or `podman`.
- **The interface has no powers.** It sends named requests (`rpc.rs`) and gets data back. It can name paths only for the list of files on this computer, where the engine refuses private keys and asks in a system dialog before it touches a private place. Every other choice of a file happens in a system dialog opened by the engine. Anything that runs on your computer or unlocks a saved secret is agreed to in a system dialog as well.
- **One data file**: `~/Library/Application Support/app.patchbay.desktop/patchbay.json` on macOS and `%LOCALAPPDATA%\app.patchbay.desktop\patchbay.json` on Windows, readable only by you and replaced in one step so a crash cannot leave half a file.
- **Output is metered.** The interface reports what it has drawn. If a server sends faster than that, the engine stops reading until the screen catches up.
- **Tabs are groups of panes.** `src/lib/layout.ts` decides where each one goes, without knowing what is in it.
- **Who can get in is what the server says** (`session/access.rs`). One script reads the account's `authorized_keys` and, where it may, the server's own log of sign-ins. If the server is set to look for keys in other places as well, the page says so instead of guessing.
- **Databases are opened by their own clients** (`databases.rs`). The client runs on the server in a terminal, so nothing has to be installed on your computer, and everything the client can do works. `Answering` stands between it and the screen, and answers the password prompt.
- **A command is done when its prompt is back** (`src/terminal/doing.ts`). The line up to the cursor is remembered when someone starts to type, and compared once the output has been quiet for a moment. This works in any shell, in tmux, in containers and in databases, and needs nothing on the server. `src/lib/watch.ts` looks at a server's status every 20 seconds for GPUs, disks and programs. Both live in the page, so the window asks the system not to put it to sleep while it is hidden.
- **Dragging is done with pointer events** (`src/lib/copies.ts`). The browser's own drag and drop is not available, because the window uses it for files from the Finder or File Explorer.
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
| Paths on the Files page | As they are | `C:\Users` is `/C:/Users` inside, a shared folder is `/\\server\share/…`, and `/` lists the drives. Only `here.rs` and `pathHere` know | `session/here.rs`, `src/lib/platform.ts` |
| Hidden files | Begin with a dot | Begin with a dot, or are marked as hidden | `session/here.rs` |
| Names that cannot be here | Nearly none | `:` `*` `?` `"` and others become `_` in copies from a server | `session/files.rs` |
| Private places | `~/Library`, `/Library`, hidden folders | `AppData`, `ProgramData`, the PowerShell folders, folders that begin with a dot | `core.rs` |
| Deleting here | The Bin | The Recycle Bin. If something does not fit in it, Windows asks first | `platform.rs`, `win.rs` |
| Notifications | Notification Centre | Toasts, which need the shortcut the installer makes | `platform.rs`, `win.rs` |
| Copying a saved password | Marked as concealed | Kept out of the clipboard history and of the cloud clipboard | `platform.rs`, `win.rs` |
| Asking the owner | Touch ID or login password | Windows Hello: face, fingerprint or PIN | `platform.rs`, `win.rs` |
| Editing a server's file | The default text editor | The app for `.txt` files. Opened by its own type, a script would run | `platform.rs`, `win.rs` |
| New versions | "Update now" replaces the app | Shown on GitHub | `updates.rs`, `platform.rs` |
| Other terminals | `.command` file | Started directly | `external.rs`, `platform.rs` |
| Menu bar | Yes | No. It would sit in the window and take Ctrl keys from the shell | `src-tauri/src/lib.rs` |
| Words and shortcuts | ⌘ | Ctrl+Shift | `src/lib/platform.ts` |

The interface runs in WebKit on macOS and in WebView2, which is Chromium, on Windows. `.github/workflows/windows.yml` tests the engine on Windows and builds the installer.
