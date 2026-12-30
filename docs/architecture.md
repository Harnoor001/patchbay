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
- **Every profile has a protocol**: SSH, FTP, Telnet or a serial port (`session/ftp.rs`, `session/telnet.rs`, `session/serial.rs`). FTP has only files, Telnet and serial ports have only a terminal. Status, commands, ports, databases and access need SSH, so the engine refuses them for the others and the interface does not offer them (`speaksSsh` and `hasFiles` in `src/lib/hosts.ts`). Telnet and FTP reach their server through `session/reach.rs`, which can pass through jump hosts.
- **FTP keeps one connection for lists and up to three for files**, because one connection can do only one thing at a time. If the server allows fewer, they take turns. Lists come in three kinds, for programs, from Unix and from Windows (`session/listing.rs`). A file is uploaded under another name, its size is compared, and only then does it take its place. Many servers want each file to continue the encrypted session of its connection, so TLS 1.2 is tried first, where that works any number of times. In TLS 1.3 it takes a ticket for each, and a connection without tickets is replaced (`session/tls.rs`).
- **Files are lists that can be copied between.** `session/files.rs` copies from one list to another without knowing what is behind them. `session/disk.rs` is where they differ: this Mac, SFTP, FTP, or plain commands and the `scp` protocol for servers without SFTP (`session/scp.rs`). To see files as another user, `session/switch.rs` starts the server's own `sftp-server` through `su` or `sudo`. Two lists of one server copy with `cp`, so large files do not travel.
- **Servers need nothing installed.** Files use SFTP or `scp`. Status comes from one small `sh` loop that reads `/proc`, `df` and `nvidia-smi`, and ends as soon as Patchbay stops asking. Containers go through the server's own `docker` or `podman`.
- **The interface has no powers.** It sends named requests (`rpc.rs`) and gets data back. It can name paths only for the list of files on this Mac, where the engine refuses private keys and asks in a system dialog before it touches a private place. Every other choice of a file happens in a system dialog opened by the engine. Anything that runs on the Mac or unlocks a saved secret is agreed to in a system dialog as well.
- **One data file**: `~/Library/Application Support/app.patchbay.desktop/patchbay.json`, readable only by you and replaced in one step so a crash cannot leave half a file.
- **Output is metered.** The interface reports what it has drawn. If a server sends faster than that, the engine stops reading until the screen catches up.
- **Tabs are groups of panes.** `src/lib/layout.ts` decides where each one goes, without knowing what is in it.
- **Who can get in is what the server says** (`session/access.rs`). One script reads the account's `authorized_keys` and, where it may, the server's own log of sign-ins. If the server is set to look for keys in other places as well, the page says so instead of guessing.
- **Databases are opened by their own clients** (`databases.rs`). The client runs on the server in a terminal, so nothing has to be installed on the Mac, and everything the client can do works. `Answering` stands between it and the screen, and answers the password prompt.
- **A command is done when its prompt is back** (`src/terminal/doing.ts`). The line up to the cursor is remembered when someone starts to type, and compared once the output has been quiet for a moment. This works in any shell, in tmux, in containers and in databases, and needs nothing on the server. `src/lib/watch.ts` looks at a server's status every 20 seconds for GPUs, disks and programs. Both live in the page, so the window asks macOS not to put it to sleep while it is hidden.
- **Dragging is done with pointer events** (`src/lib/copies.ts`). The browser's own drag and drop is not available, because the window uses it for files from the Finder.
- **Terminals live outside React** in `src/terminal/sessions.ts`, so switching pages never disturbs one.

## Opening another terminal

The engine writes a small ssh config and a `.command` file, both readable only by you, and asks macOS to open that file in the chosen app. Every value in it has been checked and quoted. Host keys are checked against the same `known_hosts`. Saved passwords are not passed on, because there is no safe way to do it.
