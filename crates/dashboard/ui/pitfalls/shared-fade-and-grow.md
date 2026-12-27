# A part hid itself, jumped or snapped while it eased

When: You show, hide, fold or replace a part with a motion.
Do: Use `common::Fade`, `Grow`, `ease_box` or `ease_folds`. A motion ends exactly at the resting layout. Of two contents in one place, only one can be read. Slide with `transform`, never with `left` or `top`.
Why: A hand-made motion knows only one start and one end size.
Check: the jump detector in `tests/e2e/dashboard.js` fails on a layout shift; its part "Folds and loads" fails on a step after an ease ended.
Seen: web app.

## Cases

### `AnimatedShow` can hide itself while `when` is true

`AnimatedShow` starts a hide timer each time it reruns with `when` false but remembers only the last. A form that loads sets `val` and `orig` one after the other, so `when` (`val != orig`) reruns false twice; the first timer fires later. A change within 200 ms shows "Changes detected!" and hides it at once, so nothing can be saved or cancelled until the next change (#158).
*Avoid:* use `common::Fade` (it puts `when` behind a `Memo`), not `AnimatedShow`. Same class: the page wrapper read the access level straight from the signal, so every access answer rebuilt the open page and could drop edits; it reads a `Memo` of the level now. When a reactive closure builds a whole page or form, read derived values through a `Memo`, not a signal that is set again with the same content.

### A fold or a card eased to the wrong size and snapped at the end

The side menu sections jumped when they opened or closed. The shared ease (`common::ease_box`, used by `Grow`) set `overflow:hidden` on the box while it eased. A box with hidden overflow can shrink below its content in a flex column. The side menu is a flex column of fixed height that scrolls, so the section eased to the room that was left (or to nothing in a short window) and snapped to its full length when the ease ended. A closed `Grow` box also kept the flex `gap` beside it, so the rows below moved 4 px at the start and the end.

The same kind of fault was in other places:
- The folds made with `<details>` (Advanced, More options, How it works) opened and closed at once. Two other folds had their own motion (`.cond`, a CSS grid) or none (`class:hide` on Backups).
- A settings page showed its cards at once when they had loaded, and a card that got its preview or text later grew in one step.
- `Cards` moved every card into its column again on each size change. Moving an element in the page ends its running ease at once, so no card ease could finish. It also moved a card to another column after the page showed, because the first answer of its size observer counted as a new width.
- The dashboard is zoomed (`--z`), so a screen rectangle (`getBoundingClientRect`) is not a CSS height. A height read that way and set as a style eased to a size 10 % too large.
- Removing an inline height to read the natural height ends a running height transition.

*Avoid:* one ease for every fold and size change, all in `common.rs`: `ease_box` (`Grow`), `ease_folds` (every `<details>` with `FoldArrow`) and `ease_loads` (what takes the place of `Working` fades in, what waited below a loading part fades in, a card eases to its new height). The eased box gets `overflow:clip` (children's margins still collapse through it), `flex-shrink:0` and `min-height:0`; a closed `Grow` box is out of the flow. Read heights with `css_height`, never from the screen rectangle. Do not move an element that is in its place. A new fold uses `Grow` or a `<details>` with `FoldArrow`, never a class that hides it.

*Check:* the UI test `every_fold_uses_the_shared_ease` (motion.rs) fails on a fold arrow with no `Grow` and on the old `.cond` fold. The browser sweep part "Folds and loads" (tests/e2e/dashboard.js) follows the side menu in a short window and an Advanced fold frame by frame (no step of more than half the way in one frame) and fails when the cards of a settings page show at full strength in their first frame. The jump detector (`jumps.js`) judges only what shows and lets through the moves under a box that eases, so the page-open check covers every card ease. The browser does not report layout shifts in the half second after a click, so a fold is checked with `motion.js`, not with the jump detector alone.

### A front page scene switch showed a double image

The switch was a cross-fade (old scene fades out while moving down 48 px, new one fades in over it); for about half of it both were half visible, two sets of text and two orange labels showing through each other. A check on single frames in a headless browser found the motion "as written". *Avoid:* a switch between two pieces of content in one place never shows both readable: the old one leaves fast (0.1 s), the new one starts when the old is gone and settles with an ease-out (a linear end reads as a snap). Check motion in a recording from a real browser at the owner's window size (about 1070 px wide, also 1920 and 390) and with a slow CPU, beside the reference when there is one; look at the recording, not one still.

### A part that moved in twice lost its second move

A page part snapped to its place or showed at once, with no fade. A tab click moves the content in twice within a few frames: once when the page shows, once from the tab line. `motion::play_once` takes the class of a move away when the move ends or is cut off. The second move can have the same class as the first, and the late event of the first one then took the class of the second one, which stopped it. The sweep also saw the Anti Nuke limits page snap by 7 px once as it opened. This cause is likely for that jump, but not proven.
*Avoid:* an event of an animation says what happened to one run, not what runs now. Before it changes the part, look at what runs on the part (`motion::runs`).
*Check:* the part "Route tabs" of `tests/e2e/dashboard.js` clicks two tabs right after each other and fails when a part in view does not reach the end of its move.

### A row under a switch moved the page at once (2026-11-25): A switch that turns a part off showed or hid the "Not in use right now" line of each card at once (26 px), and a fixed check on the Overview took its row away at once (75 px): every card below jumped.

**A switch that turns a part off showed or hid the "Not in use right now" line of each card at once (26 px), and a fixed check on the Overview took its row away at once (75 px): every card below jumped.** `Show` adds and removes in one frame.
**Fix:** `Grow` (`common.rs`) eases the box (height, padding, margin, border) and the opacity from the place it has now to its resting place, read from the element, so the last frame is the resting frame; it closes before it removes. `eased` keeps a row that leaves at its place until it has closed. Used for the off line and the conditional fields of every settings card (`form.rs`) and the Overview check rows.
**Check:** the jump detector (the layout-shift observer plus a frame-by-frame watch of every running animation) found these; `tests/e2e/dashboard.js` checks that a route tab click keeps its tab row.

### A system toggle jumped left while its toast showed

`Fade` wraps its child in `AnimatedShow`'s `<div>`. The toast is `position:fixed`, but the empty wrapper is not, so in the Overview card footer (`.sys .foot`, flex `space-between`) it became a third flex item and pushed the toggle to the middle.
*Avoid:* `Fade` gives its wrapper class `fade-wrap` (`display:contents`). A component that adds a wrapper element must not change the layout of where it is dropped; check it inside a flex row.

### Front page: the switch ended with a jump

The new scene sat a little right while it moved, with no real fade, and jumped when it stopped (paused at 299.9 ms of 300 ms: about 20,000 pixels differed from the finished page, text about 1 px off). Cause: a scene is placed with `translate` and `scale` set to fractions (fit values `--dx`, `--k`). While animating it was its own layer at a fractional position; when the motion ended the browser dropped the layer and the text snapped to a pixel. `getBoundingClientRect` showed no difference, so a position check passed. The fade was `ease-out` (new scene at 74% in the first 40% of the time), so the cross-fade looked like a pop. *Avoid:* a motion ends exactly at the resting layout. An animated piece keeps its layer when it rests (`will-change:transform,opacity` on `.feat-shot > .scene` and `.fx`), so the first resting frame is the last animated frame. (The even cross-fade is replaced by a fast fade out, then an ease-out rise; see "A front page scene switch showed a double image".) Check a motion by recording (pause at 0, 25, 50, 75 and 99.9% and compare; the page at 99.9% must equal the rested page), never from still screenshots or rectangle numbers alone.
Owner rule: the big front page buttons show nothing on hover or when pressed except the 97 % press-down; the `::before` layer is gone. Do not add a hover or pressed highlight to them again. The rule of "Hover and focus lines come from the element's own geometry" still holds for any other outline.

### The side menu jumped 4 px at the end of a close

A side menu title and its rows stood side by side in the menu, a flex column with a gap. The closed rows went out of the page only at the end of the ease, and the gap before them went with them. With the menu scrolled to its end, the whole menu moved 4 px at once, about 130 ms after the ease had stopped. The sweep saw it once in four runs, because it looked only for a step of more than half the way.
*Avoid:* a title and the part it opens are one box. The space between them is the part's own padding, which the ease takes away. A gap of the parent never stands next to a part that `Grow` takes out.
*Check:* the part "Folds and loads" of `tests/e2e/dashboard.js` fails on a move that comes after the ease stood still for 100 ms.

### The side menu jumped when a section closed while the menu was scrolled to its end

`ease_box` reads the closed size of a part with the part taken out of the layout for a moment (`display:none`). The content of the menu is then shorter. Firefox moves a box that is scrolled near its end up at that read, and keeps the new place. So the menu stood at its end place before the ease began, and the ease only faded the section out. Chromium did not move the scroll at the read, but it did when the scroll place was read again after the closed size was set.

*Avoid:* read the scroll places with `scroll_places` before any size read, and set them again with `put_back` once the start of the ease is drawn, before its end values are set. The fold ease of `<details>` (`ease_folds`) does the same.

*Check:* the UI test `a_size_read_keeps_the_scroll_place` (motion.rs) fails on a size read in `common.rs` with no `scroll_places` before it and no `put_back` after it. The browser sweep part "Folds and loads" closes the last side menu section with the menu scrolled to its end and fails on a step of more than half the way in one frame (Chromium). The Firefox case was checked by hand with the same steps.

### The tab line slide counted as a jump in CI

The browser sweep failed now and then with "route tabs ... jumped" on `.tabs::after`. The bar slid with a transition on `left`, so every frame of the slide was a layout shift, and a long slide moves about 12 px in its first frame of 1/60 s, the limit of the jump detector. *Avoid:* a part that slides moves with `transform`; a change of `left` or `top` in an animation is a layout shift. *Check:* the `route tabs` part of `tests/e2e/dashboard.js` runs the jump detector over each tab click.
