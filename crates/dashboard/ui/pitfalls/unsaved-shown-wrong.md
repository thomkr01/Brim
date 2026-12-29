# A setting asked to save although it was not changed

When: You compare a draft with the saved values.
Do: Ask `same::same` or `same::same_draft`, never `!=`.
Why: The same setting can be written in two ways.
Check: `tools/ui-guard.mjs` in CI job `dashboard-ui`.
Seen: web app.

## Cases

### A second Save in the form editor closed the form again

The server stored another value than was sent: it dropped a close time that was over and opened the form. The draft kept the old time, so the next Save sent it back and the form closed, while the page said "Saved.".
*Avoid:* after a save, take what the server changes into the draft (`take_stored` in `formedit.rs`). Test: `a_second_save_does_not_send_back_a_passed_close_time`.

### A setting set back to its saved value still asked to save

The save bar and the leave guard compared the page with the saved settings by a plain `!=`. A chip or a role switched off and on again went to the end of its list, and a field that was never saved got an explicit off, empty or default value. Both showed the saved value and still counted as a change.
*Avoid:* ask `same::same` (settings) or `same::same_draft` (an editor's draft), never `!=` on two JSON values. A field writes through `Field::set`, which gives the saved value back (`same::write`); a page that draws `Field` on its own data gives it the saved copy with `provide_context(Start(..))`. A list with no order goes into `NO_ORDER` by its key; a list that people order stays out, so a new order still asks. A default that is on is no empty field: off is a real change there.
*Check:* `tools/ui-guard.mjs`, `tests/e2e/putback.js` (each field of every settings page and editor changed and set back), and the tests in `same.rs`.
