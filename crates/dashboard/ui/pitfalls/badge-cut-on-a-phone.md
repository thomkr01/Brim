# A channel badge was cut and ran over the row menu on a phone

Below 900 px, Channel Setup capped a row's badge at 7em. "Members read only" is wider than that, and the badge cannot wrap, so a phone showed only part of it and the text ran over the ⋮ button.
*Avoid:* a badge gets no narrow cap of its own. On a phone the row wraps, so a long badge moves to the next line whole (`.cs .tr` in the 600 px rule).
*Check:* the `overflow` part of `tests/e2e/deep.js` at 390 px on Channel Setup, after a real 1-click setup.
