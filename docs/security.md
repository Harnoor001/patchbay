# Security

| Rule | How it is kept |
|---|---|
| Private keys stay on this computer | Read only to sign in, wiped from memory afterwards. No request returns private key data, so the interface cannot show it. Uploads refuse private key files of any kind and leave them out of folders. Backups do not contain them. |
| Only public keys can be shared | Copy, export and share build their text from the public half. There is no such request for the private half. |
| No plaintext passwords | Saved only in Keychain, or in Credential Manager on Windows, and only when asked. The data file records just that one exists. |
| Putting a key on a server | Only the public half is sent, as input rather than inside a command. The new key must sign in before the host uses it, and before an old one is taken off. The server's key file is replaced in one step, and only while the new key is in it. |
| Entering a saved password | Where `sudo` asks for it, a button sends the saved password from there straight to that server. The interface never receives it. It is offered only for the account you signed in with, on that host's own terminal, and only when you press the button. |
| Saved passwords can ask for you | With this on, a saved password or passphrase is used only after Touch ID or your login password on a Mac, or Windows Hello on Windows, at most every five minutes. Turning it off asks too. |
| Nothing runs on this computer unasked | A proxy command runs only after you allow that exact command in a system dialog, which the interface cannot answer. Terminals on this computer are off until you allow them the same way. |
| Nothing secret in logs | The app has no log: neither the engine, the shell nor the interface writes one. Errors from Keychain and Credential Manager are replaced with plain messages before they can carry a value. The interface tests search the page, the data file and all output for the passwords they used. |
| Servers are verified | Checked against `~/.ssh/known_hosts` before any sign-in. New servers are shown with their fingerprint. A changed key stops the connection, and replacing it takes a separate confirmation. The old file is kept as `known_hosts.old`. A server with a certificate is accepted only if you trust the authority that signed it, for that name, on that day, and neither is revoked. |
| No command injection | Addresses, usernames and jump hosts are checked, and values starting with `-` are refused. The only thing a shell on this computer ever reads is a proxy command you allowed, and only plain characters are filled into it. |
| Ports stay private | Ports open on this computer listen on `127.0.0.1` only, so other computers on the network cannot use them. |
| Files are not lost | Generating and importing never overwrite. Uploads and downloads ask or take a new name when a file is already there. Removing a key from Patchbay leaves its files alone. |
| Backups are encrypted | Argon2id and XChaCha20-Poly1305, with a passphrase only you know. Saved passwords go in only if you tick the box. |
| No contact without asking | Patchbay talks to your servers, and to GitHub only when you look for a new version or switch on the daily check. That request carries nothing about you. |
| Updates are the real thing | On a Mac, "Update now" downloads the release from GitHub, checks it against its published checksum, and then against the signature of the app that is running. An app signed with any other key is refused, and so is an older version. The replaced app goes to the Trash. On Windows, Patchbay only opens the release on GitHub. |
| The window is locked down | Strict content policy, no remote pages, no navigation, and a short list of allowed commands. |

Four things to know about features that lend trust. **Agent forwarding** is off by default: while you are connected, whoever controls that server can sign in elsewhere with your keys. **X11 forwarding** is off by default too: a program on that server can see and control your other windows in XQuartz, or in the X server you use on Windows, and read what you type in them. The server is given a made-up display password, never the real one. **Typing in all panes** sends what you type to every terminal in the tab, passwords included, so a dark bar marks each of them. **The password button** goes by the words on the screen, and a server you do not trust could print those words, so use it only on servers you would type the password into.

What it does not protect against: other software running as you can read the same key files and ask for the same saved passwords, as with any SSH client. This is easier on Windows, where Credential Manager does not ask you before giving a password to another program of yours. Windows Hello guards what Patchbay does, not Credential Manager itself. X servers for Windows, such as VcXsrv, may be set to let in any program or computer that can reach them. That is their setting, not Patchbay's, so leave their access control on.

On Windows, the OpenSSH agent keeps the keys added to it, even after a restart, until they are removed. That is how the service works, not something Patchbay chooses.
