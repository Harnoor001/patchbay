<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="128" alt="">
</p>
<h1 align="center">Patchbay</h1>
<p align="center">An SSH manager for macOS and Windows that shows which key opens which server.</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/hosts-dark.png">
  <img src="docs/hosts-light.png" alt="A list of servers in large type, each followed by a coloured cursor, with the details of one beside it">
</picture>

Every server is a name with a cursor after it. The colour of the cursor is the key that opens the server. A line means you are not connected, a block means you are. Click a name to see its address, key and last lines of its terminal, and click again to connect.

The name comes from the panel in a studio or telephone exchange where cables join one socket to another. This one joins your keys to your servers.

Everything stays on your computer. There is no account, sync or analytics.

## Features

**Hosts**
- Name, address, username, port, tags, notes, workspaces and pinning
- Start typing anywhere to find one, and filter by tag, sign-in method and status
- Several profiles for one server, such as direct, through a bastion, or as another user
- Jump hosts, proxy commands, startup commands, environment variables, agent forwarding, and X11 forwarding with [XQuartz](https://www.xquartz.org) on a Mac or an X server such as [VcXsrv](https://github.com/marchaesen/vcxsrv) on Windows
- Test a connection before saving it
- Paste a whole `ssh user@host -p 2222 -J bastion` command and the form fills itself in

**SSH keys**
- Finds the keys in `~/.ssh` and shows type, fingerprint and every server each one opens
- Points out missing halves, mismatched pairs and files other accounts can read
- Generates Ed25519, RSA and ECDSA keys, and imports existing ones without overwriting anything
- Puts a key on a server and checks that it works before using it
- Warns about weak and old keys, and replaces one everywhere it is used
- Copies, exports and shares public keys. Private keys cannot be shown, copied or shared
- Uses a certificate that lies beside a key, and says when it has expired

**Sessions**
- Several terminals at once in tabs and split panes, with find, resize and full colour
- Type in all panes at once
- Sign in with a key, a passphrase, the SSH agent, a password, or a one-time code
- Where `sudo` asks for your password, a button enters the saved one
- Reconnects by itself when the network drops, and keeps the scrollback
- Keeps programs running on the server between visits, with `tmux`
- Brings back your tabs next time, if you like
- A terminal on your own computer, if you allow it
- Or open any server in another terminal instead, once or always: iTerm, Terminal, Warp or kitty on a Mac, and Windows Terminal, PowerShell or Command Prompt on Windows

**Files, ports and commands**
- Browse a server's files beside its terminal. Upload, download, rename, delete, or edit one in your own editor
- Open a port with one click: a notebook on the server in your browser, a page on your computer for the server, or a SOCKS proxy
- Save commands, and run one on several servers with the results side by side
- See processor, memory, disk and GPU use as it changes, and open a shell in a Docker or Podman container

**Protection**
- Touch ID or Windows Hello before a saved password is used
- Encrypted backups, which never contain private keys
- Trust a certificate authority once, and every server it vouches for is known

**Looks**
- Light and dark, following your computer or not
- One setting for the size of the whole interface, and another for the terminal

**~/.ssh/config**
- Imported on first launch, including aliases, `IdentityFile`, `ProxyJump`, `ProxyCommand`, forwarded ports and more
- Watched for new entries, and never written to

| Terminal | Keys |
|---|---|
| ![A terminal session in the dark theme](docs/sessions-dark.png) | ![A key, and the servers it opens](docs/keys-light.png) |
| **Files beside a terminal** | **Server status** |
| ![A folder on the server next to a terminal](docs/files-light.png) | ![Processor, memory, GPUs and containers](docs/server-dark.png) |
| **One command on several servers** | **Ports** |
| ![The output of a command from two servers](docs/commands-light.png) | ![A port that leads to a notebook on the server](docs/ports-dark.png) |

## Install

There is no ready-made download yet, so build it from source. You need [Rust](https://rustup.rs) and Node 22 or later. The first build takes several minutes.

### macOS

You need macOS 13 or later and the Xcode command line tools (`xcode-select --install`).

```sh
git clone https://github.com/ips610/patchbay.git
cd patchbay
npm install
scripts/release.sh
cp -R target/release/bundle/macos/Patchbay.app /Applications/
```

The script also makes a disk image in `target/release/bundle/dmg`.

To sign with your own certificate, pass its name: `scripts/release.sh "My Certificate"`. Without an Apple Developer ID, macOS blocks the app on other Macs until the user allows it in System Settings, under Privacy & Security.

### Windows

You need Windows 10 or 11 and the [C++ build tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), with "Desktop development with C++" ticked.

```powershell
git clone https://github.com/ips610/patchbay.git
cd patchbay
npm install
npm run release:windows
```

Then run the installer in `target\release\bundle\nsis`. It installs for your account only and needs no administrator rights. It is not signed, so on another computer Windows shows "Windows protected your PC" until you choose More info, then Run anyway.

## Shortcuts

| Mac | Windows | Action |
|---|---|---|
| `⌘K` | `Ctrl+Shift+K` | Find or connect |
| `⌘N` / `⇧⌘N` | `Ctrl+Shift+N` / `Ctrl+Shift+G` | New host / new key |
| `⌘1` to `⌘9`, `⌃Tab` | `Ctrl+Alt+1` to `Ctrl+Alt+9`, `Ctrl+Tab` | Switch tab |
| `⌘D` / `⇧⌘D` | `Ctrl+Shift+D` / `Ctrl+Shift+E` | Split right / down |
| `⌘]` / `⌘[` | `Ctrl+Alt+→` / `Ctrl+Alt+←` | Next / previous pane |
| `⌥⌘I` | `Ctrl+Alt+Shift+I` | Type in all panes |
| `⇧⌘F` / `⇧⌘I` | `Ctrl+Shift+O` / `Ctrl+Shift+I` | Files / server status |
| `⇧⌘T` | `Ctrl+Shift+L` | Terminal on this computer |
| `⌘W` | `Ctrl+Shift+W` | Close pane |
| `⌘R` | `Ctrl+Shift+R` | Reconnect. `Enter` in an ended session does the same |
| `⌘⏎` | `Ctrl+Shift+Enter` | Enter the saved password where `sudo` asks |
| `⌘F` | `Ctrl+Shift+F` | Find in the terminal or the list |
| `⌘C` / `⌘V` | `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste in the terminal |
| `⌘+` / `⌘-` / `⌘0` | `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Bigger / smaller / usual text: the terminal's when one is in front, the interface's elsewhere |
| `↑` `↓`, `Enter` | `↑` `↓`, `Enter` | Choose a name in a list, then open it |

On Windows, Ctrl with a letter always goes to the shell. The one exception is `Ctrl+C`, which copies when text is selected.

## Security

- Private keys are read only to sign in. Nothing in the app can return their contents to the interface.
- Passwords and passphrases are saved only in the macOS Keychain or Windows Credential Manager, and only when you ask.
- Servers are checked against `~/.ssh/known_hosts`. If a server's key changes, the connection stops with a clear warning.
- The app keeps no log.

Details are in [docs/security.md](docs/security.md). Please report security problems privately through GitHub's security advisories, not in a public issue.

## Development

Built with Rust ([russh](https://github.com/Eugeny/russh)), [Tauri](https://tauri.app), React and [xterm.js](https://xtermjs.org). See [how it is built](docs/architecture.md) and [the design](docs/design.md).

```sh
npm run app                       # run it with live reload

npm test                          # parsing, search, layout, formatting

e2e/sshd/up.sh                    # throwaway SSH server in Docker, local only
e2e/engine.sh                     # every engine test, most of them against that server
cargo build -p patchbay-bridge
npx playwright-core install webkit
npm run test:ui                   # the real interface against that server, headless
                                  # (BROWSER=chromium for the engine Windows uses)
npm run test:app                  # a session inside the real app window
docker compose -f e2e/sshd/compose.yml down
```

The tests make their own throwaway keys in `e2e/.run`, which git ignores. They never touch `~/.ssh`.

## Not supported yet

Remote desktops (RDP, VNC), FTP, Telnet and serial ports. Config entries that use an unsupported option are imported with a note saying what was left out. Files can be dropped in from the Finder or File Explorer but not dragged out to it. The share sheet and "Update now" are only on macOS: on Windows, Patchbay says when there is a new version and shows it on GitHub. Linux has not been built as an app or tested.

## Contributors

- [Ishpuneet Singh](https://github.com/ips610): Patchbay, for macOS
- [Harnoor Singh Khalsa](https://github.com/Harnoor001): the Windows version

## Licence

[MIT](LICENSE). Fonts, terminal colours and libraries by others are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
