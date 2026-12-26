# A popup, list or bubble opened in the wrong place or was cut off

When: You add a popup, list, menu, bubble, dialog or toast.
Do: Use the shared part (`Tip`, `ListPick`, `Modal`, `place_bubble`). It stays inside the window and is placed again when its content changes. A list in a dialog is `position:fixed`. The layers are: page, dialog, question, toast.
Why: A parent with a transform, a scroll box or a later content change moves it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A popup placed once, before its content is complete

A popup was moved into the window only when it opened. A list that loaded later made it taller and it ran off the bottom. `msgparts::fit` now checks again each time the popup changes size, so every popup that calls it stays inside the window. The e2e colour picker step fails if the popup leaves the window at a desktop, a phone and a low window size. Swatches take their shape from one rule (a circle), not from the row radius, so a size change cannot turn dots into squares.

### A popup that grows after it opened ran off the screen

The footer-time popup grows when "Date and time" adds the calendar, but the move-up check ran once on open, so the time box was cut off.
*Avoid:* a popup that moves itself to stay on screen checks again whenever its content can change (the Message Builder popup re-checks on every message change).

### A question box opened behind the dialog that asked it

`ask()` (common.rs) used the same z-index as page dialogs and comes earlier in the page, so a dialog that opened it covered it ("Save as template" showed no name box; the page looked frozen). *Avoid:* the box of `ask()` has the class `modal top` (z-index 55, above dialogs, under the toast). A new overlay that can open from inside a dialog uses `top` too. Run the flow in a browser to the end: a click that works in a test with force can hide a box nobody can see.

### A tapped info card slid off the left side of a phone.

A tap sends mouseenter and focus at once, so `place_bubble` ran twice. The first call started the card's slide; the second read the card in the middle of it and moved it by that wrong place.
*Avoid:* `place_bubble` turns the slide off before it clears the old place and reads the card. Check a tap with a touch phone profile, not only a hover.

### A transform on a parent moves its popup too

`transform:scale` on `.tip` (info icon hover) also scaled the card inside, so it was wider than measured and crossed the screen edge on a phone.
*Avoid:* animate the icon (`.tip .i`), not the element that holds the popup. `Tip` (`common.rs`) places the card on open: shifted to stay inside `main` and the screen, below the icon near the header. `DEEP_ONLY=overflow` opens every info card and checks it.

### An error from a dialog's Save showed behind the dialog

The toast had `z-index:41` and a `.modal` has 50, so a refused save from a dialog that stays open (per-command settings) showed dimmed under the scrim and could not be clicked away.

*Avoid:* the toast is the top layer (`z-index:60`); nothing a page opens goes above it. Check a dialog that sends a request while it stays open with a refused save.

### An info box covered the text it explains, and a nowrap parent kept its text on one line

`place_bubble` always put the box centred above the icon, over the rows above, and the box inherited `white-space:nowrap` from `.nb` so a long text ran out of its box. *Avoid:* one rule for every info icon and hover card (`place_bubble` in `ui/src/common.rs`): beside the icon on its line (class `right`, else `left`) when no text or control is under that space (`text_at`), else centred above, below when the header would cover it. The box always stays inside the page area or the dialog card. `.bubble` sets `white-space:normal`.

### The Add feed dialog: both choices orange, a cut-off help bubble, a stray line (Feeds)

1. **Both source buttons were orange.** `.seg` (the two-choice selector) had no rule of its own; every page scoped it (`.cs .seg`, `.mcard .seg`, `.pop .seg`, `.send .seg`, `.chpick .seg`), so Feeds (with its sort control too) got plain orange buttons and no "open" state. *Avoid:* `.seg` has a base rule in `style.css` (muted buttons, the open one orange); a scoped rule only adds to it.
2. **A help bubble was cut at the dialog's edge, with a thin line along its bottom.** `.modal .card` scrolls (`overflow:auto`), so an absolutely placed `.tip .bubble` is clipped by the card and widens its scroll area (the line is the horizontal scrollbar). `Tip` placed the bubble inside `main`, which is wider than a dialog. *Avoid:* `Tip` measures against the dialog card when it sits in one (sideways and upward), else the page area. Every `Tip` in a dialog (Feeds, Commands settings, Permits, Channel Setup push) uses it.
3. **A grey "Type the YouTube channel." line read like an error and moved the buttons.** *Avoid:* say a missing field once, on the field's own hint line and on the disabled button's tooltip, never as a line between the form and its buttons.

### The picker list was cut off inside a dialog

`ListPick`'s open list was `position:absolute`; a dialog (`.modal`, `overflow:auto`) or a card with hidden overflow clips or scrolls it (Feeds "Change" dialog showed three rows). *Avoid:* the list is `position:fixed` (`.lpl`), placed from the box's rectangle every animation frame while open. It opens below, or above when less than 160 px is below; height capped to the room on screen; it scrolls inside (`overscroll-behavior:contain`). The page is scaled by `--z` zoom on the root, so offsets are divided by the ratio of the rectangle width to `offsetWidth`. Escape closes only the list while open. A new popup list uses the same pattern, never `position:absolute` inside a dialog. `tests/e2e/dashboard.js` opens the Feeds dialog picker at desktop and phone size and checks the list is inside the window, on top and next to its box.
