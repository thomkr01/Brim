# A late answer was written to what is open now

When: A page writes state after an await.
Do: Check that the same item is still open (an open counter) before the write.
Why: The person went on while the request ran.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A reply was written into the message opened after it.

`save` wrote `cur` after its awaits, so switching to another message mid-save put the first one's id and Sent state into the second. *Avoid:* an async reply checks that the same item is still open (an open counter) before it writes page state.
