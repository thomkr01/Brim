# A page that read its data again faded in again and restarted its loading dots

The Update page blinked during an update. Each poll answer (every second) drew the whole page again, and each time it faded in and its "Updating" dots started over.

Three causes worked together:
- The page's top switch between loading and loaded read the whole data signal (`data.with(Value::is_null)`). Each poll answer ran it again and built every card new.
- `ease_loads` took any removal of a loading sign (`.working`) as the end of a load and faded in all parts added with it. A card drawn again with its "Updating" sign removed one sign and added one, so the whole page faded in again.
- The loading dots are a CSS animation. A new element starts its animation at the start of the round, so dots drawn again jumped back.

*Avoid:* a switch between loading and loaded reads a `Memo` of the empty state, never the whole data. `ease_loads` fades in only when a part that held nothing but a loading sign leaves the page; a part with more in it is a redraw. `keep_pace` sets every new `.dots` to the clock's place in its round (`--dots-at`), so dots drawn again go on where they were.

*Check:* `tests/e2e/replay.js` follows the Update page through poll answers and a new step. It fails on any entry fade (`mv-a`, `mv-b`) or entry animation after the page settled, and on loading dots that are off the clock's place in their round.
