# Something stood in another place on another page or row

When: You place a header button, a bar, a row's end or an Undo.
Do: The end of a row is one slot with one width. A fixed bar starts at `--content-left`. The scroll bar keeps its place. A hidden part takes no room. A state change changes what a card holds, never its place.
Why: A neighbour's size or a scroll bar pushed it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### Hidden row buttons pushed the badges away from the row menu

On a wide screen a Channel Setup row kept room for its Rename and Delete buttons, which were invisible until the row was hovered. The badges stood far left of the ⋮ menu with an empty gap, and a long name sent its badge under it while the line still looked empty.
*Avoid:* a hidden part takes no room in a row. Actions that a row offers go into its ⋮ menu, so nothing in the row shows or hides on hover.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a hidden item that takes room in a flex row on any page, a badge that stands away from the ⋮, and a badge under the name while the line has room.

### The account button moved between pages

Long pages get a scrollbar, short ones (server list, Commands) do not. With classic scrollbars (Mac with a mouse, Windows) it takes about 15 px, so the header's right side (bell, theme, account) jumped left on long pages. Headless test browsers hide scrollbars, so tests never saw it.
*Avoid:* `html { scrollbar-gutter: stable; }` on every page. To check a layout jump, launch the test browser without `--hide-scrollbars`.

### The push bar and the top message stood centred on the window

The "1 change not pushed yet" bar and the message at the top of a page were centred on the whole window. The side menu takes the left part of the window, so on a 1024 px screen the bar lay over the menu and hid a switch, and on a wide screen the message stood left of the page title.
*Avoid:* a fixed bar or message starts at `--content-left`, the left edge of the content beside the menu, and centres with `margin-inline:auto`. It never uses `left:50%` with a transform. `--content-left` comes from the menu width token `--nav-w` and is 0 where the menu is hidden.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a visible `.bar` or `.toast` whose centre is not the centre of `main`, also once with a pending change on Channel Setup.

### The Update page drew the run card in two places, so it jumped

The run card (steps, bar, result) was a card of its own. It stood under the Running / Newest card while the run was "queued" and above it once "running", and the old run showed as "Last update" when idle. After the press the loading sign first showed low on the page and then jumped to the top. *Avoid:* the run part (steps, bar) stays inside the update box (`head` in `ui/src/update.rs`), which shows while an update is on offer or runs, with the title and the loading sign; only a finished run moves to the Running box. A state change only changes the content of the box. A state change only changes the content of that card. The page is built from the `still` memo (the step clock left out), so a poll does not draw the card again. "Brim is up to date" shows only when no run is queued or running. Never put a state's card in another order or place.

### Undo of a deleted row stood in another column than the row menus

When a Channel Setup row was marked deleted, its Undo button took the place of the ⋮ menu with another width. The badge and Undo moved left, so the row end of a marked row did not line up with the other rows. Category rows had a smaller font, so their ⋮ also stood a little to the side.
*Avoid:* the end of a row is one slot with one width (`--icon-btn` at the UI font size). The ⋮ and the Undo of a deleted row are centred in that slot, on all widths.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports channel rows whose ⋮ or Undo do not share one column, also once with a row marked deleted.
