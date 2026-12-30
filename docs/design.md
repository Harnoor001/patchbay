# Design

A patchbay is the panel in a studio or telephone exchange where cords join one socket to another. Keys and servers have the same relationship, so the app draws it.

- **Colour means one thing: which key.** Eight cord colours, chosen per key. Everything else is ink on panel. Red appears only for errors, amber only for warnings.
- **Status is a shape.** Empty socket: not connected. Plugged: connected. Arc: connecting. Cross: failed. The word is always there too.
- **Rows, not cards.** Hosts are compared with each other, so they line up.
- **Meters are ink.** They turn red, with a sign, only when a disk or the memory is nearly full. A busy processor is doing its job.
- **Danger is slow.** Trusting a new server takes one press. Replacing a changed key takes two, and the default is to disconnect. Dropping a key on a host asks before anything changes on the server.
- **Type**: Archivo, slightly widened for titles. Commit Mono for addresses, fingerprints and the terminal.
- **Contrast**: text is at least 4.5:1 and cords at least 3:1, in both themes.
- **Motion** only follows an action, and stops when the system asks for less.

Tokens are at the top of `src/styles/app.css`. Terminal colours are in `src/terminal/themes.ts`.
