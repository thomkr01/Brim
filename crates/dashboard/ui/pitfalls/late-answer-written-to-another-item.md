# A late answer was written to what is open now

When: A page writes state after an await.
Do: Check that the same item is still open (an open counter) before the write.
Why: The person went on while the request ran.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A failed read left one event's message under the name of another

The Feeds page set the picked GitHub event before it read that event's message. After a failed read, Save wrote the old text to the new event. *Avoid:* set the target of an editor only together with what the editor shows. Test: none, it needs a browser.

### A reply was written into the message opened after it.

`save` wrote `cur` after its awaits, so switching to another message mid-save put the first one's id and Sent state into the second. *Avoid:* an async reply checks that the same item is still open (an open counter) before it writes page state.

### An older preview or statistics answer replaced a newer one

Each choice in the layout file box sent a new preview, and each pick on the statistics page a new load, with no request number. The list could show one choice while Load, or the picker, held another. *Avoid:* count the requests in a `StoredValue` and drop every answer that is not the newest.
