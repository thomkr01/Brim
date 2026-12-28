# A drag dropped at the wrong place

When: You change how a dragged row finds its place.
Do: Use `Sorter` and read the places at the start of the drag.
Why: The rows move while you read them.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A changed premade graph went to the end of the page

The copy took the place of its premade card only in the stored order, and that order names only cards that somebody moved. On a server where nobody had, the copy showed after every premade card.
*Avoid:* change a place in the order as shown, not in the stored one. Test: `a_changed_premade_card_takes_its_place`.

### The drop place was read from rows that move, and a mouse drag was cancelled by its own grip

While rows make room, the row under the pointer changes, so a place read with `elementFromPoint` flipped: the gap, the line and the landing place disagreed (small rows most). *Avoid:* read the place from the rows' positions at the start (`Grip` in `common.rs` keeps them) and take the row nearest to the middle of the dragged row. Also: the browser sends `pointercancel` to a grip when a native drag starts, and the grip ended the drag on it, so a slow mouse drag did nothing. *Avoid:* the grip drags by pointer events for every pointer type and cancels the native drag with `mousedown` `preventDefault`; a mouse pointer's `pointercancel` is ignored. A row that is dragged keeps `translate` inline only while it is dragged; `reset` in `Grip` clears it with the others' shifts in the same task as the reorder, so nothing jumps.
