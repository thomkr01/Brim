# A warning row put its bold title in a thin column

A `.checks.warn` row was a flex row, so its sign hung to the left. A row with a bold title and text after it became two flex items, and on a phone the title wrapped into a thin column of single words.
*Avoid:* a list row with mixed text is never a flex row. The sign has its own place in the row's left padding (`position:absolute`), so every line starts at one edge by construction, not by an indent that guesses the width of the sign.
*Check:* the `overflow` part of `tests/e2e/deep.js` on Lockdown › Settings, after a real 1-click setup that leaves one issue in the Compatibility check: no squeezed text, and every line of a `.checks.warn` row starts at one edge.
