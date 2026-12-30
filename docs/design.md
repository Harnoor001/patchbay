# Design

A terminal has one thing that is alive: its cursor. Patchbay is black, white and one cursor.

- **The cursor is the only colour.** It stands after every name. Its colour is the key that opens that server: eight colours, chosen per key, in the same order in light and dark. Red appears only when something failed.
- **Its shape is the state.** A line on the ground: not connected. A full block: connected. One that rises and falls: on its way. The word is always there too, for people who do not see colour or shape. The cursor inside the terminal has the same colour, so the key follows you in.
- **Names are the interface.** They are set as large as the window allows and all at one size, because a list of five servers is something to read, not to scan with a magnifying glass. The size comes from the number of names and the longest of them.
- **Every page is the same page.** Names on the left, what there is to know about the chosen one on the right, and what can be done in words along the bottom. Hosts, keys, ports, commands and settings differ only in what the names are. Files is the one exception, because copying takes two places.
- **Dragging says what it will do.** The words under the pointer name the folder and the server before anything is let go, and the place that would receive the files is marked. It always copies.
- **No boxes.** No cards, frames, shadows or gradients on a page. Space separates things. A thin line appears only where two lists meet.
- **What is shown is real.** The lines beside a connected host are the last lines of its terminal, as they arrive.
- **Danger is slow.** Trusting a new server takes one press. Replacing a changed key takes two, and the default is to disconnect.
- **Type**: Mona Sans for everything that is said. Commit Mono for addresses, fingerprints, figures that change, and the terminal.
- **Keyboard first.** Typing finds, the arrow keys choose, Return opens. No field has to be clicked before that works.
- **Size**: the stylesheet is written in pixels and built in `rem`, so the text size setting scales the whole interface from one number. The terminal keeps its own size.
- **Contrast**: words are at least 4.5:1 and cursors at least 3:1. The interface tests measure this on every page, light and dark.
- **Motion** follows an action. When you connect, the name you clicked glides to where the connection is shown. Nothing moves by itself when the system asks for less motion.

The colours of the keys are in `src/lib/cords.ts`, the terminal's in `src/terminal/themes.ts`, and the app icon is drawn by `scripts/icon.mjs`.
