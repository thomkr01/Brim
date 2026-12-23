# The buttons of an Overview row ran out of the row on a phone

On a phone the Overview put the buttons of a row (Fix, Keep) on their own line, but the button group could not shrink (`flex:none`). With two buttons it was wider than the row, so Keep stuck out. Rows also wrapped only where a rule for that one kind of row said so.
*Avoid:* every note row wraps, from the shared row rule. Its button group may shrink to the row's width and wraps its own buttons (`.note.chk > .acts`). No row kind gets a wrap rule of its own.
*Check:* the `overflow` part of `tests/e2e/deep.js` at 390 px on the Overview, after a 1-click setup.
