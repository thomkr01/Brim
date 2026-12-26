# A drop drew its marks wrong

When: You change a list that people sort by dragging.
Do: Use `Sorter`: one `.droplin` element on the page, `data-key` on every row, `body.dropped` after the drop.
Why: The row is drawn again after the drop, so marks on the row move or start over.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A drop line drawn on a row rides with the row.

The line was the `::after` of a neighbouring row, so it moved with that row while rows made room (it travelled), the carried box covered it, and it needed one offset rule per list. *Avoid:* the drop mark is one `.droplin` element on the page (in `Sorter`), an outline of the held row: it fades out, then fades in at the place the row will land, in the room the other rows made. New lists get it for free.

### A row that is re-drawn after a drop fades its selected look in again, and a drop into another list lands a few pixels off the glide.

The page draws new row elements after the drop; a selected one started plain and faded to selected in 200 ms, which looked like the box jumping away and back. Rows without `data-key` also could not glide the last few pixels (the gap between lists). *Avoid:* every sortable row carries `data-key` (the item id); `Sorter` puts `body.dropped` for 500 ms after a drop so new rows show their look at once.
