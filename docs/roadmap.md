# Roadmap

Design worked out on 30 Dec 2026. None of it is built yet.

**Base for most of it: share one signed-in connection.** Keep `Arc<Connection>` per session. `OpenRequest` gains a mode (shell, link without a shell, run a command, forward) and `share: session id`, so files, ports, status and split panes need no second sign-in. russh 0.67 allows this: opening channels and `tcpip_forward` take `&self`.

| Feature | How |
|---|---|
| Files | `russh-sftp` 4. Panel beside a terminal, or its own tab. Local paths only from system dialogs or drops. Clean server file names, never overwrite silently, do not follow linked folders |
| Ports | Local, remote and SOCKS, on 127.0.0.1 only. A Ports page with a switch each. A forward outlives the tab it started from |
| Put a key on a server | Dropping a key offers "use it" or "install it, then use it". Key goes through stdin, never in the command. Prove the new key signs in before switching |
| Replace a key | The same, host by host. Old files are never deleted |
| Split panes, type in all | Tabs gain a group. Extra panes share the connection |
| tmux, reconnect | `sh -c` with `tmux new-session -A`, plain shell if missing. A separate name per pane, or panes mirror each other |
| Saved commands, several hosts | Commands page. One result per host |
| Server status | One channel, one loop that waits for a line on stdin, so nothing is left running. `/proc`, `df`, `nvidia-smi` |
| Touch ID | LocalAuthentication before a saved secret is read. Turning it off also asks |
| ProxyCommand | Ask before a command runs the first time. Refuse unusual characters in `%h` and `%r`. Add Homebrew to PATH |
| Weak and old keys | DSA, RSA under 2048, older than 3 years |
| Encrypted backup | Argon2id and XChaCha20-Poly1305. Never private keys. Saved passwords only if asked |
| Also | Local terminal, agent forwarding, Docker containers, restore tabs, more terminal colours |

**Take care**
- `ConfigEntry::signature` must change only for entries that use a new setting, or every imported host shows as changed.
- Raise `SCHEMA_VERSION` to 2, so an older app does not drop new data.
- Update checks contact GitHub, so ask first, and correct the privacy text.
- The update signing key stays outside the repo.
- Do not sign public downloads with a certificate that contains an email address.

**Borrowing code.** Tabby and electerm are both MIT, so their code may be reused if their copyright notice and licence text are included. They are TypeScript/Angular and JavaScript/Electron, so ideas and behaviour carry over better than code. Check the licence of anything they bundle separately.
