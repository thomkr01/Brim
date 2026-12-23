# A page that read its data again faded in again and restarted its loading dots

The Update page blinked during an update. Each poll answer (every second) drew the whole page again, and each time it faded in and its "Updating" dots started over.

Three causes worked together:
- The page's top switch between loading and loaded read the whole data signal (`data.with(Value::is_null)`). Each poll answer ran it again and built every card new.
- `ease_loads` took any removal of a loading sign (`.working`) as the end of a load and faded in all parts added with it. A card drawn again with its "Updating" sign removed one sign and added one, so the whole page faded in again.
- The loading dots are a CSS animation. A new element starts its animation at the start of the round, so dots drawn again jumped back.

*Avoid:* a switch between loading and loaded reads a `Memo` of the empty state, never the whole data. `ease_loads` fades in only when a part that held nothing but a loading sign leaves the page; a part with more in it is a redraw. `keep_pace` sets every new `.dots` to the clock's place in its round (`--dots-at`), so dots drawn again go on where they were.

*Check:* `tests/e2e/replay.js` follows the Update page through poll answers and a new step. It fails on any entry fade (`mv-a`, `mv-b`) or entry animation after the page settled, and on loading dots that are off the clock's place in their round.

## Other pages blinked on a refresh for four more reasons

- A button that saves shows the loading sign. `ease_loads` took the end of that sign for the end of a page load, and it faded in every part that came with it, on the whole page: the lists beside a saved tag, a schedule or a trigger.
- A part kept the class of its entry fade (`mv-a`, `mv-b`). A browser plays the animation of a class again when the part is moved in the page. A new row on top of a list moves all rows below it, so they all faded in again.
- A member name that was not known yet hid the table around it and all that follows on the page, until its answer came. A page that opens waits for its names already (`pageload.rs`), so the rule only emptied pages that were in view.
- The Refresh button opened the page like a new one: outlines, then a fade.

*Avoid:* `pageload::load_ended` is the one rule for the end of a load, and only what comes in the place of the loading line fades in. `motion::play_once` takes the class of a move away when the move ends. CSS never hides what follows a part that can come back after the page showed. A list shows new rows only when the names of their members are known (`records::named`, or `learn_names` with `.await` before the data is set), because a name that comes later changes the width of its column. `pageload::begin_again` keeps a still copy of the page in view until the page built anew is there.

*Check:* the list `READS` in `tests/e2e/replay.js` holds every timer, save and event that reads data of an open page again. `watch` in `tests/e2e/motion.js` fails on a text or picture that goes and comes back, on an entry fade, and on a placeholder in a page that was there. `tools/e2e-lint.mjs` fails on a timer of the web app with no `// replay: <name>` line above it, or with a name that is not in `READS`.
