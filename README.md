<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="128" alt="">
</p>
<h1 align="center">Patchbay</h1>
<p align="center">A native macOS SSH manager that shows which key opens which server.</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/hosts-dark.png">
  <img src="docs/hosts-light.png" alt="A list of servers in large type, each followed by a coloured cursor, with the details of one beside it">
</picture>

Every server is a name with a cursor after it. The colour of the cursor is the key that opens the server. A line means you are not connected, a block means you are. Click a name to see its address, key and last lines of its terminal, and click again to connect.

The name comes from the panel in a studio or telephone exchange where cables join one socket to another. This one joins your keys to your servers.

Everything stays on your Mac. There is no account, sync or analytics.

## Features

**Hosts**
- Name, address, username, port, tags, notes, workspaces and pinning
- Start typing anywhere to find one, and filter by tag, sign-in method and status
- Several profiles for one server, such as direct, through a bastion, or as another user
- Jump hosts, proxy commands, startup commands, environment variables, agent forwarding, and X11 forwarding with [XQuartz](https://www.xquartz.org)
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
- A terminal on your own Mac, if you allow it
- Or open any server in iTerm, Terminal, Warp or kitty instead, once or always

**Files, ports and commands**
- Browse a server's files beside its terminal. Upload, download, rename, delete, or edit one in your own editor
- Open a port with one click: a notebook on the server in your browser, a page on your Mac for the server, or a SOCKS proxy
- Save commands, and run one on several servers with the results side by side
- See processor, memory, disk and GPU use as it changes, and open a shell in a Docker or Podman container

**Protection**
- Touch ID before a saved password is used
- Encrypted backups, which never contain private keys
- Trust a certificate authority once, and every server it vouches for is known

**Looks**
- Light and dark, following your Mac or not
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

There is no ready-made download yet, so build it from source. You need macOS 13 or later, [Rust](https://rustup.rs), Node 22 or later, and the Xcode command line tools (`xcode-select --install`).

```sh
git clone https://github.com/ips610/patchbay.git
cd patchbay
npm install
scripts/release.sh
cp -R target/release/bundle/macos/Patchbay.app /Applications/
```

The first build takes several minutes. The script also makes a disk image in `target/release/bundle/dmg`.

To sign with your own certificate, pass its name: `scripts/release.sh "My Certificate"`. Without an Apple Developer ID, macOS blocks the app on other Macs until the user allows it in System Settings, under Privacy & Security.

## Shortcuts

| Keys | Action |
|---|---|
| `⌘K` | Find or connect |
| `⌘N` / `⇧⌘N` | New host / new key |
| `⌘1` to `⌘9`, `⌃Tab` | Switch tab |
| `⌘D` / `⇧⌘D` | Split right / down |
| `⌘]` / `⌘[` | Next / previous pane |
| `⌥⌘I` | Type in all panes |
| `⇧⌘F` / `⇧⌘I` | Files / server status |
| `⇧⌘T` | Terminal on this Mac |
| `⌘W` | Close pane |
| `⌘R`, or `Enter` in an ended session | Reconnect |
| `⌘⏎` | Enter the saved password where `sudo` asks |
| `⌘F` | Find in the terminal or the list |
| `⌘+` / `⌘-` / `⌘0` | Bigger / smaller / usual text: the terminal's when one is in front, the interface's elsewhere |
| `↑` `↓`, `Enter` | Choose a name in a list, then open it |

## Security

- Private keys are read only to sign in. Nothing in the app can return their contents to the interface.
- Passwords and passphrases are saved only in the macOS Keychain, and only when you ask.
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
npm run test:app                  # a session inside the real app window
docker compose -f e2e/sshd/compose.yml down
```

The tests make their own throwaway keys in `e2e/.run`, which git ignores. They never touch `~/.ssh`.

## Not supported yet

Remote desktops (RDP, VNC), FTP, Telnet and serial ports. Config entries that use an unsupported option are imported with a note saying what was left out. Files can be dropped in from the Finder but not dragged out to it. Only macOS has been built and tested.

## Licence

[MIT](LICENSE). Fonts, terminal colours and libraries by others are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
