# Security

| Rule | How it is kept |
|---|---|
| Private keys stay on this Mac | Read only to sign in, wiped from memory afterwards. No request returns private key data, so the interface cannot show it. |
| Only public keys can be shared | Copy, export and share build their text from the public half. There is no such request for the private half. |
| No plaintext passwords | Saved only in Keychain, and only when asked. The data file records just that one exists. |
| Nothing secret in logs | The app has no log: neither the engine, the shell nor the interface writes one. Keychain errors are replaced with plain messages before they can carry a value. The interface tests search the page, the data file and all output for the passwords they used. |
| Servers are verified | Checked against `~/.ssh/known_hosts` before any sign-in. New servers are shown with their fingerprint. A changed key stops the connection, and replacing it takes a separate confirmation. The old file is kept as `known_hosts.old`. |
| No command injection | No shell is involved in connecting. Addresses, usernames and jump hosts are checked, and values starting with `-` are refused. |
| Files are not lost | Generating and importing never overwrite. Removing a key from Patchbay leaves its files alone. |
| The window is locked down | Strict content policy, no remote pages, no navigation, and a short list of allowed commands. |

What it does not protect against: other software running as you can read the same key files and ask for the same Keychain items, as with any SSH client.
