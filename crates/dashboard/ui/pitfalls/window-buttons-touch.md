# The buttons at the foot of a window stood against each other
The class `acts` had a style only in some places (in a `.row`, in the question box). A window that used it alone got no gap.
*Avoid:* a row of buttons has the class `acts`, styled once for every place; a window adds only its alignment.
*Check:* `tools/ui-centring.mjs` (the shared `.acts` rule with a gap) and the gap measure in `tests/e2e/unsaved.js`.
