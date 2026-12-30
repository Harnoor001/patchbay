# Design

A patchbay is the panel in a studio or telephone exchange where cords join one socket to another. Keys and servers have the same relationship, so the app is built like one: a lacquered case, a panel of metal sockets, and cables that hang between them.

- **A cable's colour means one thing: which key.** Eight cord colours, chosen per key, the same in every theme and finish. Red appears only for errors, amber only for warnings.
- **Status is where the plug is.** In its socket: connected. Lying beside it: not connected. A turning arc: connecting. A cross: failed. The word is always there too.
- **Light on a cable is real.** It runs from the server's end when that server sends something. Nothing glows for show.
- **The finish is one hue.** `--h` and `--c` at the top of `src/styles/app.css` make every surface, line and shade of ink, in light and dark. Ultramarine, oxblood, evergreen and graphite are four pairs of numbers.
- **The panel is the one bold thing.** It appears where a key meets a server: the overview, a key's own page, and while connecting. Lists stay rows on a plain sheet, so hosts line up and can be compared.
- **Danger is slow.** Trusting a new server takes one press. Replacing a changed key takes two, and the default is to disconnect. Dropping a key on a host asks before anything changes on the server.
- **Type**: National Park, drawn from the routed letters on park signs, which are cut the way a panel is engraved. Commit Mono for addresses, fingerprints, figures that change, and the terminal.
- **Size**: the stylesheet is written in pixels and built in `rem`, so the text size setting scales the whole interface from one number. The terminal keeps its own size.
- **Contrast**: words are at least 4.5:1 and cords at least 3:1. The interface tests measure this on every screen, in every finish, light and dark.
- **Motion** follows an action or real traffic. Cables lag, swing and settle when an end moves. All of it stops when the system asks for less.

Terminal colours are in `src/terminal/themes.ts`, and the app icon is drawn by `scripts/icon.mjs`.
