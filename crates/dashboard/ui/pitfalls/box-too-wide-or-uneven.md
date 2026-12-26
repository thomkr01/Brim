# A box did not fit its place on some width

When: You set a width, a column split or a text in a box.
Do: Let layout decide: `auto-fill` with `minmax`, `Cards`, `min-width:0; max-width:100%`. Look at the room after the menu, not the window. Test the widths in the browser tests.
Why: It was looked at on one screen width.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A list field was narrower than the fields around it and cut its text.

The comma list (Ticket types, word lists) puts its input in a `.fullrow` box with the Export and Import links under it. The rule that makes a field fill its row matches only `.row input`, so the input in the box kept the browser width. *Avoid:* a box that wraps a field gives the field the full width (`.fullrow > input`); check a new field wrapper next to a plain field on the same card.

### A wizard card was wider than a phone screen.

A flex item (`.split > div`), the preview (`min-width:220px`) and the text inputs kept their own minimum width. *Avoid:* a flex item that holds inputs gets `min-width:0; max-width:100%`; a fixed `min-width` uses `min(…, 100%)`. Check each wizard step at 390 px and 320 px.

### Overview cards: the last one sat alone on a third row.

The tile grid had a rule that moved the 6th card to column 2 (and the 9th at medium width) so nine cards read as 5 + 4 centred. A tenth card (Community) was added and the rule stayed, so row 2 was offset and the last card wrapped alone. Root cause: a layout rule tied to a card count. *Avoid:* `.tiles` is `repeat(auto-fill, minmax(280px, 1fr))` with no `nth-child` position rule, so any number of cards fills each row with what fits at any width, and an incomplete last row stays left-aligned. A new card needs no CSS. Never write a grid rule for a card count or position.

### The CONGRATS line wrapped in a narrow preview or editor.

The first confetti and then the last one are dropped by container queries on `.md` and `.ed`, with limits in em that were measured (the word and the confetti have different widths in the preview, the desktop editor and the phone editor). Guessed limits dropped a confetti too early. *Avoid:* when the icon size, the letter spacing or the word changes, measure again: find the smallest box width where each case stays on one line, and set the limits in `style.css` to those widths.

### The Moderation page had a much larger gap above its first card than the other module pages.

The On/Off line put its On text and its Off text on top of each other (one grid cell, the unused one hidden), so the line kept its height when the module was switched. The Off text holds the long list of what stops, which is three lines on Moderation, so the hidden text sized the line on that page only. The spacing tokens were used; the extra height came from hidden content. *Avoid:* a hidden overlay that keeps a box's size holds only texts of about the same length on every page; long, per-page text goes in its own row that eases in (`Grow`). *Check:* the e2e sweep fails when the On/Off line differs in height between module pages.

### The preview did not start level with the editor's message (2026-11-25)

On a message page the preview card began at the hint, the editor card at the toolbar, so the two Brim rows sat at different heights. *Avoid:* on a wide screen the two cards share the rows of `.msplit.two` (title, hint, toolbar, message, add buttons) through `subgrid` in `style.css`; each part names its row, and the preview's body sits in the message row (the text box row in JSON view). A new child of the editor card needs a row there, or it lands on top of another. The front page scenes (`.builder`) and the phone layout keep the old flow.

### The Tickets settings page had an empty left side beside a long right column.

`Cards` split the cards between two columns by hand weights (rows per card, plus a fixed extra for a preview). The panel message preview is far taller than its weight said, so the right column grew long while the left one stayed short, and wide windows used CSS columns with their own split. *Avoid:* a page never sizes or places a card by hand; `Cards` places each card from its real height (`place` in `common.rs`) at every window width. *Check:* `tools/ui-sizes.mjs` fails on CSS columns or a grid on `.cards` and on hand weights, and the e2e sweep checks every settings page at 390, 1400 and 2560 px.

### Two columns at 1000 to 1070 px broke the editor (2026-11-25)

The message page split into two columns from 901 px, but the page keeps a 285 px menu, so each column was about 240 px at 1000 px and the editor text wrapped one letter per line. It was already so before the level change (the columns were never changed). *Avoid:* judge a split by the room left after the menu, not the window width: `.msplit.two` is two columns only from 1280 px and stacks (preview under the editor) below that. Check a layout change at 1070, 1000 and 800 px in a real browser, since 1070 px is the owner's window.
