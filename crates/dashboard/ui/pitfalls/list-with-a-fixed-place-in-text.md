# A warning row or a banner had its text in a thin column

When: A row or card mixes a sign, bold text and normal text, or has no picture.
Do: Give the sign its own place in the padding and keep the text one block. Give a missing picture a fallback.
Why: Each piece of text became its own column.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A warning row put its bold title in a thin column

A `.checks.warn` row was a flex row, so its sign hung to the left. A row with a bold title and text after it became two flex items, and on a phone the title wrapped into a thin column of single words.
*Avoid:* a list row with mixed text is never a flex row. The sign has its own place in the row's left padding (`position:absolute`), so every line starts at one edge by construction, not by an indent that guesses the width of the sign.
*Check:* the `overflow` part of `tests/e2e/deep.js` on Lockdown › Settings, after a real 1-click setup that leaves one issue in the Compatibility check: no squeezed text, and every line of a `.checks.warn` row starts at one edge.

### Server card without banner.

Discord sends `banner` in the guild list only for servers with a banner (boost level 2); most have none, so cards showed an empty gradient. *Avoid:* fall back to the zoomed, blurred icon (`overflow:hidden` on the parent). A button in a flex row needs `flex:none; white-space:nowrap`, or a long name wraps it.
