<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="128" alt="">
</p>
<h1 align="center">Patchbay</h1>
<p align="center">A native macOS SSH manager that shows which key opens which server.</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/overview-dark.png">
  <img src="docs/overview-light.png" alt="The Overview: keys on the left, servers on the right, joined by coloured cords">
</picture>

A patchbay is the panel in a studio or telephone exchange where cords join one socket to another. Here, keys are the plugs and servers are the sockets. Click a server to get a terminal on it. Drag a key to a server to use that key there.

Everything stays on your Mac. There is no account, sync or analytics.

## Features

**Hosts**
- Name, address, username, port, tags, notes, workspaces and pinning
- Instant search, and filters for tag, sign-in method and status
- Several profiles for one server, such as direct, through a bastion, or as another user
- Jump hosts, startup commands and environment variables
- Test a connection before saving it
- Paste a whole `ssh user@host -p 2222 -J bastion` command and the form fills itself in

**SSH keys**
- Finds the keys in `~/.ssh` and shows type, fingerprint and the servers that use each one
- Points out missing halves, mismatched pairs and files other accounts can read
- Generates Ed25519, RSA and ECDSA keys, and imports existing ones without overwriting anything
- Copies, exports and shares public keys. Private keys cannot be shown, copied or shared

**Sessions**
- Several terminals at once in tabs, with find, resize and full colour
- Sign in with a key, a passphrase, the SSH agent, a password, or a one-time code
- Reconnect with Enter and keep the scrollback
- Or open any server in iTerm, Terminal, Warp or kitty instead, once or always

**~/.ssh/config**
- Imported on first launch, including aliases, `IdentityFile`, `ProxyJump` and ports
- Watched for new entries, and never written to

| Terminal | Keys |
|---|---|
| ![A terminal session in the dark theme](docs/sessions-dark.png) | ![The key manager](docs/keys-light.png) |
| **Hosts** | **Editing a host** |
| ![The host list, grouped by workspace](docs/hosts-light.png) | ![The host editor](docs/sheet-light.png) |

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
| `⌘1` to `⌘9`, `⌃Tab` | Switch session |
| `⌘W` | Close session |
| `⌘R`, or `Enter` in an ended session | Reconnect |
| `⌘F` | Find in the terminal or the host list |
| `⌘B` | Show or hide the sidebar |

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

npm test                          # parsing, search, formatting
cargo test -p patchbay-core       # keys, config import, storage

e2e/sshd/up.sh                    # throwaway SSH server in Docker, local only
cargo test -p patchbay-core --test live -- --ignored
cargo build -p patchbay-bridge
npx playwright-core install webkit
npm run test:ui                   # the real interface against that server, headless
npm run test:app                  # a session inside the real app window
docker compose -f e2e/sshd/compose.yml down
```

The tests make their own throwaway keys in `e2e/.run`, which git ignores. They never touch `~/.ssh`.

## Not supported yet

`ProxyCommand`, port forwarding, file transfer, agent and X11 forwarding, and host certificates. Config entries that use them are imported with a note saying what was left out. Only macOS has been built and tested.

## Licence

[MIT](LICENSE)
