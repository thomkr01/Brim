# A row, name, field or popup ran out of its box on a narrow screen

When: You add a row, a table, a button group, a badge or a text that can be long.
Do: Let it wrap and shrink (`min-width:0; max-width:100%`, `overflow-wrap:anywhere`). Lists of rows are `.rows`; tables are `.data` with `data-label` on the cells. Look at 390 px with a long name and with all buttons.
Why: It was looked at on a wide screen with short names.
Check: the widths part of `tests/e2e/deep.js` on work branches; `tools/ui-sizes.mjs` for rows in a chip box and tables with no class.
Seen: web app.

## Cases

### A channel badge was cut and ran over the row menu on a phone

Below 900 px, Channel Setup capped a row's badge at 7em. "Members read only" is wider than that, and the badge cannot wrap, so a phone showed only part of it and the text ran over the ⋮ button.
*Avoid:* a badge gets no narrow cap of its own. The name and its badges share one column (`.nmline`), so on any width a badge that does not fit goes under the name whole, the name breaks only inside a word longer than the column, and the row menu stays at the side.
*Check:* the `overflow` part of `tests/e2e/deep.js` at 390 px on Channel Setup, after a real 1-click setup.

### A five-column table squeezed into strips on a phone (Anti Nuke rule coverage)

The table scrolled sideways inside its card, but the columns still shrank first: notes were one or two words per line and "Exempt permits" sat past the screen edge.

*Avoid:* every table is `table.data`; on a phone each row turns into a block, so every cell after the first that shows a value needs `data-label` with its column name, or it shows with no label. A cell with no label (buttons, a detail row) takes the full width. A grid of cells (Channel Setup's Advanced grid) is `table.data matrix` and stays a scrolling table. `tools/ui-sizes.mjs` fails on a `<table>` without class `data`. The overflow test ignores text that is only scrolled out of a horizontal scroll strip (the wizard steps).

### A hidden popup still makes the page wider

The info card (`.tip .bubble`) is only `opacity:0` until hovered, so it still takes layout room. Near the right edge at 390 px it pushed the page sideways.
*Avoid:* `main` has `overflow-x:clip` (clip, not hidden, so vertical overflow and sticky parts work). A new popup hidden with opacity or transform must also stay inside `main`, as `Tip`'s `place` does when shown. Check: at 390 px `document.documentElement.scrollWidth` equals the viewport width on every page.

### A labelled field ran off the right edge on a phone.

`.field` is an inline flex row of a label and an input; an input keeps its own minimum width, so on a narrow screen the row grew past the card and the box was cut off (Secure my account). *Avoid:* `.field` stays inside its parent (`max-width:100%`) and its input may shrink (`min-width:0`).

### A long link in a Discord preview ran past the message box

A long link had no break point and ran outside the box on a phone. *Avoid:* the text column of `.dmsg` has `overflow-wrap:anywhere`. Check at 390 px with a long link.

### A long server name broke the button beside it

In the top bar on a phone, a long server name took the room of "Close setup", whose text then stood on two lines.

*Avoid:* in the header every child keeps its size (`header > * { flex:none }`), and only the text that may give way shrinks, with dots at its end (`min-width:0`, `text-overflow:ellipsis`). No width in pixels.

*Check:* "phone" in `tests/e2e/setup.js` opens the setup with a long server name.

### A long string without spaces in a table cell widened the page

The Raider List evidence table shows Detail JSON (`{"case_kind":"ban","case_no":1}`) in a `<code>` cell with no break points; at 390 px it pushed past the card.
*Avoid:* `td code` wraps anywhere (`style.css`). A new cell with an id, JSON or URL uses `<code>` or its own `overflow-wrap:anywhere`.

### A long variable chip ran out of the editor box

A chip had `white-space:nowrap` and no width limit; a long name pushed it under the next column, and on a phone it was cut at the screen edge. *Avoid:* an inline part has `max-width:100%` and wraps inside itself (`overflow-wrap:anywhere`); a variable chip breaks after `_` and `.` (`<wbr>`), so the whole name stays readable and two names that start alike are never cut to the same text. No ellipsis on a name. Check in the narrowest column and at 390 px.

### Cards in `.cards` shrank to their text, and a row's drag did nothing with a mouse

The New form page put its choice cards straight into `.cards`. That class is a flex row made for page columns (`.col`), so a card shrank to its text and sat at the left. *Avoid:* fixed-size cards go in `.home-grid` (equal cards that fill their columns); `.newform` keeps two columns from 900 px. Also on the form editor, the question rows and the answer-option rows had the drop and finger code but no `draggable`, so a mouse could not drag them. *Avoid:* a row with inputs inside is draggable only after a mouse press on its grip (`on_grip` in `formedit.rs`), so the text boxes keep text selection. The chips under a question start where the title starts (`--grip` in `style.css`).

### Feed rows: Row buttons moved with the text.

- **Row buttons moved with the text.** `<span class="sp">` grew only inside parents with their own `X .sp { flex:1 }` rule; `.frow` had none, so Edit and ⋯ jumped when the status line changed. *Avoid:* `.sp { flex:1 }` is one global rule; a spacer works in every flex row. Controls sit after the `.sp`; the text block has `min-width:0`. On a phone the row is a grid (owner's layout): icon, title (with chip, in `.ftitle`) and switch on the top line, details and error lines over the whole width (`.fmain` is `display:contents` there), ⋯ and Edit on the last line at the right. A `<details>` in a row needs `margin:0`.

### Layout breaks that only show at some widths or with long text

Switch help text was squeezed into thin columns, and at 390 px the header was wider than the screen (avatar cut off, search over the logo).
*Avoid:* a switch's help text sits on its own line under the label (`.tog > .muted`). On a phone, header links that do not fit go into the account menu (`.m-only`). `DEEP_ONLY=overflow node tests/e2e/deep.js` checks every page at 1400, 1024 and 390 px for text outside its box, cut off, overlapping or squeezed.

### On a phone, a Channel Setup name broke inside a word

A row put the name, its chip ("New", "Pushing"), the pencil and the bin on one line. On a phone the name got only the room left over, and `overflow-wrap:anywhere` broke it letter by letter ("cha / nnel"). Avoid: the name and its chip sit in one box (`.nmw`, `display:contents` on a wide screen, so nothing changes there). On a phone the box takes the free room, a chip that does not fit goes under the name, the name breaks only between words, and the pencil and bin of a selected row open on their own line under it with a height change that is animated. The rule block sits after the base `.cs .tr` rule: placed before it, the base `padding` won. The row shade on hover is for a mouse only (`hover:hover`): on a phone a tapped row kept it.

### Rows in a chip box ran out of their cards

The auto warn actions on Moderation › Settings sat in `.pick`, a short scroll box made for chips. Each action is a row of fields (points, action, seconds, Remove). The rows did not wrap in the card's width, so on every window width the fields ran out of the card and over the card under it. A 1-click setup saves two warn actions, so the rows showed on every server after a setup. The appeal form fields had the same fault, and it was fixed only in their own place. The custom log types used the same box.
*Avoid:* a `.pick` holds chips only. A list of rows is `<div class="rows">`, where each row wraps in the card's width.
*Check:* `tools/ui-sizes.mjs` (CI job `dashboard-ui`) refuses a `<div class="row">` inside a `.pick`. The `overflow` part of `tests/e2e/deep.js` at 1400, 1024 and 390 px.

### Text and controls ran out of their cards on narrow screens

The deep sweep found four places. The appeal link (one long word) ran past the screen on a phone: only some places let `code` break, each with its own rule. The appeal form fields sat in `.pick`, which is a short scroll box for chips, so the field rows were cut off and the preview lay over them. Channel Setup put its two cards side by side from a window width, not from the room the cards had, so at 1024 px the kind pick and Add stuck out of the Channels card. *Avoid:* `code` breaks anywhere in one shared rule. A part is used only for its own job: a list of rows sits in `.rows`, never in `.pick`. A grid makes a second column only when each column has room for its content (`repeat(auto-fit, minmax(min(100%, ...), 1fr))`), not at a window width. *Check:* the `overflow` part of `tests/e2e/deep.js` at 1400, 1024 and 390 px, every night on `main`.

### The account menu opened off the left edge of a phone.

On a phone the header hides its spacer (`.sp`) so the search box can take the room. A page without the search box (the server list, the account pages) then left the account button in the middle of the row, and its menu, placed `right:0` under the button, ran past the left edge: every item was cut. *Avoid:* the header logo takes the free room on phones (`margin-right:auto`), so the account button stays at the right edge on every page. Check a header change on a phone both with and without the search box.

### The Add button on Channel Setup ran into the card's padding on a phone

The kind picker and the Add button are one group that could not shrink. The picker kept the width of its longest option, so on a phone the group ran past the inner edge of the card, and the space on the right was smaller than on the left. The widths check compared boxes only with the outer edge of the card, so it did not see this.
*Avoid:* a group of a field and a button may shrink to its row (`min-width:0; max-width:100%`), and the field takes what is left (`flex:1 1 auto; min-width:0`).
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a box that runs into the padding of a `.card`.

### The buttons of an Overview row ran out of the row on a phone

On a phone the Overview put the buttons of a row (Fix, Keep) on their own line, but the button group could not shrink (`flex:none`). With two buttons it was wider than the row, so Keep stuck out. Rows also wrapped only where a rule for that one kind of row said so.
*Avoid:* every note row wraps, from the shared row rule. Its button group may shrink to the row's width and wraps its own buttons (`.note.chk > .acts`). No row kind gets a wrap rule of its own.
*Check:* the `overflow` part of `tests/e2e/deep.js` at 390 px on the Overview, after a 1-click setup.

### The last column of the staff table was cut

No cell of a `table.stats` could wrap. A name with its ID needs much room, so on a usual window the table was wider than its card, and the graph in the last column was cut at the card's edge. The card scrolls sideways, but nothing shows that it does.
*Avoid:* give a table of people the class `people`. It puts each ID under its name on every width.
*Check:* look at the last column at 1500 px width with names of 15 letters or more.

### The remove × of a chip dropped to a second line

In a picked list (Verification roles, channels, aliases) the chip is a flex item beside the search box; the row shrank it until the × wrapped under the name. The × button also carries the class `link`, a flex row meant for card links. *Avoid:* a chip in a picked list keeps name and × on one line (`.pick > .chip`, `flex:none`, `white-space:nowrap`), and the × is inline (`.chip > .link`). Every chip with a remove button uses these (roles, channels, aliases, giveaway lists, extra entries). Check a part that shares a flex row with an input with a still of the real page.

### The search hint was cut on a phone.

The header search box is about 100 px wide at 320 px, and its hint "Search settings ( / )" showed as "Search s". A phone has no `/` key either. (A desktop browser window of 320 px looked "wider than the screen" only because of its 15 px scrollbar; a real phone width fits.) *Avoid:* a text that must be read in the header gets a short form on screens of 600 px and below (`search.rs`, `hint`); test a header change at 320, 360 and 390 px with a phone emulation, not a narrow desktop window.
