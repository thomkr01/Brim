# A warning row put its bold title in a thin column

A `.checks.warn` row was a flex row, so its sign hung to the left. A row with a bold title and text after it became two flex items, and on a phone the title wrapped into a thin column of single words.
*Avoid:* a list row with mixed text is never a flex row. The sign hangs by an indent (`padding-left` with a negative `text-indent`), and the row is one block of text.
*Check:* the `overflow` part of `tests/e2e/deep.js` at 390 px on Lockdown › Settings with an issue in the Compatibility check, after a real 1-click setup.
