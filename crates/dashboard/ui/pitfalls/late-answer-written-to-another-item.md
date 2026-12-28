# A late answer was written to what is open now

When: A page writes state after an await.
Do: Check that the same item is still open (an open counter) before the write.
Why: The person went on while the request ran.
Check: none for the whole kind, because a script cannot see which item an answer belongs to. `common::Newest` is the one counter to use.
Seen: web app.

## Cases

### A failed read left one event's message under the name of another

The Feeds page set the picked GitHub event before it read that event's message. After a failed read, Save wrote the old text to the new event. *Avoid:* set the target of an editor only together with what the editor shows. Test: none, it needs a browser.

### A late preview opened a window that was cancelled

Cancel of the layout file box only emptied the preview, so a preview still on its way opened the box again. *Avoid:* closing counts as a newer request: raise the request number too. Test: none, it needs a browser.

### A read that began before an edit put the old settings back

Channel Setup read its data again while a switch was saved. The answer from before the save replaced the draft. *Avoid:* a read notes the edit number when it starts, and is dropped when that number moved or a save runs. Test: none, it needs a browser.

### A reply was written into the message opened after it.

`save` wrote `cur` after its awaits, so switching to another message mid-save put the first one's id and Sent state into the second. *Avoid:* an async reply checks that the same item is still open (an open counter) before it writes page state.

### A slow delete closed the message opened after it

The server deletes each posted copy before it answers. The answer closed the builder, also when another message was open with typed changes.
*Avoid:* close an editor only when it still holds the deleted item.

### An older preview or statistics answer replaced a newer one

Each choice in the layout file box sent a new preview, and each pick on the statistics page a new load, with no request number. The list could show one choice while Load, or the picker, held another. *Avoid:* count the requests in a `StoredValue` and drop every answer that is not the newest.

### The entrants of one giveaway showed under another

Three reads wrote their answer with no question which item was open: the entrants window, the member standing on the case list, and the actions on Revert.
*Avoid:* `let still = newest.start();` before the read and `if !still() { return; }` after it (`common::Newest`). It is also false when the page is gone.
