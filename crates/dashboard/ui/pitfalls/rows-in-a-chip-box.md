# Rows in a chip box ran out of their cards

The auto warn actions on Moderation › Settings sat in `.pick`, a short scroll box made for chips. Each action is a row of fields (points, action, seconds, Remove). The rows did not wrap in the card's width, so on every window width the fields ran out of the card and over the card under it. A 1-click setup saves two warn actions, so the rows showed on every server after a setup. The appeal form fields had the same fault, and it was fixed only in their own place. The custom log types used the same box.
*Avoid:* a `.pick` holds chips only. A list of rows is `<div class="rows">`, where each row wraps in the card's width.
*Check:* `tools/ui-sizes.mjs` (CI job `dashboard-ui`) refuses a `<div class="row">` inside a `.pick`. The `overflow` part of `tests/e2e/deep.js` at 1400, 1024 and 390 px.
