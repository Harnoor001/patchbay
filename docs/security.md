# Security

| Rule | How it is kept |
|---|---|
| Private keys stay on this Mac | Read only to sign in, wiped from memory afterwards. No request returns private key data, so the interface cannot show it. Copies to a server refuse private key files of any kind, by what is in them and not by name, and leave them out of folders. Backups do not contain them. |
| Only public keys can be shared | Copy, export and share build their text from the public half. There is no such request for the private half. |
| No plaintext passwords | Saved only in Keychain, and only when asked. The data file records just that one exists. |
| Putting a key on a server | Only the public half is sent, as input rather than inside a command. The new key must sign in before the host uses it, and before an old one is taken off. The server's key file is replaced in one step, and only while the new key is in it. |
| Entering a saved password | Where `sudo` asks for it, a button sends the saved password from Keychain straight to that server. The interface never receives it. It is offered only for the account you signed in with, on that host's own terminal, and only when you press the button. |
| Saved passwords can ask for you | With Touch ID on, a saved password or passphrase is used only after Touch ID or your login password, at most every five minutes. Turning it off asks too. |
| Seeing a saved password | A server's details can show or copy its saved passwords. Touch ID or your login password is asked for each time, by the system, whatever the settings say. A shown one disappears after 30 seconds. A copied one is marked so that clipboard histories skip it, and leaves the clipboard after a minute. |
| Opening a database | Its password is never part of a command, where other users of the server could read it. The database's own client asks, and the engine answers from Keychain once, within the first moments. It is saved only after the client has let you in, and asked for again when it is refused. |
| Files as another user | The password of `su` or `sudo` is sent only as the answer to that program's own question, never as part of a command. It is asked for in the app or taken from Keychain, and saved only if you tick the box. |
| Private places on this Mac | The Files page lists your folders. Before anything is copied from or into a hidden folder of your home, `~/Library`, `/Library` or the whole home folder, the system asks you in a dialog that the interface cannot answer. Deleting on this Mac moves things to the Bin. |
| Nothing runs on this Mac unasked | A proxy command runs only after you allow that exact command in a system dialog, which the interface cannot answer. Terminals on this Mac are off until you allow them the same way. |
| Nothing secret in logs | The app has no log: neither the engine, the shell nor the interface writes one. Keychain errors are replaced with plain messages before they can carry a value. The interface tests search the page, the data file and all output for the passwords they used. |
| Servers are verified | Checked against `~/.ssh/known_hosts` before any sign-in. New servers are shown with their fingerprint. A changed key stops the connection, and replacing it takes a separate confirmation. The old file is kept as `known_hosts.old`. A server with a certificate is accepted only if you trust the authority that signed it, for that name, on that day, and neither is revoked. |
| No command injection | Addresses, usernames and jump hosts are checked, and values starting with `-` are refused. The only thing a shell on this Mac ever reads is a proxy command you allowed, and only plain characters are filled into it. |
| Ports stay private | Ports open on this Mac listen on `127.0.0.1` only, so other computers on the network cannot use them. |
| Files are not lost | Generating and importing never overwrite. Copies ask before they replace anything, and never move or delete the original. Removing a key from Patchbay leaves its files alone. |
| Backups are encrypted | Argon2id and XChaCha20-Poly1305, with a passphrase only you know. Saved passwords go in only if you tick the box. |
| No contact without asking | Patchbay talks to your servers, and to GitHub only when you look for a new version or switch on the daily check. That request carries nothing about you. |
| Updates are the real thing | "Update now" downloads the release from GitHub, checks it against its published checksum, and then against the signature of the app that is running. An app signed with any other key is refused, and so is an older version. The replaced app goes to the Trash. |
| The window is locked down | Strict content policy, no remote pages, no navigation, and a short list of allowed commands. |

Four things to know about features that lend trust. **Agent forwarding** is off by default: while you are connected, whoever controls that server can sign in elsewhere with your keys. **X11 forwarding** is off by default too: a program on that server can see and control your other XQuartz windows, and read what you type in them. The server is given a made-up display password, never the real one. **Typing in all panes** sends what you type to every terminal in the tab, passwords included, so a dark bar marks each of them. **The password button** goes by the words on the screen, and a server you do not trust could print those words, so use it only on servers you would type the password into.

What it does not protect against: other software running as you can read the same key files and ask for the same Keychain items, as with any SSH client.
