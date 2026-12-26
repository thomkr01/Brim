# A dialog or picker knew only one shape of a stored value

When: A dialog or picker is used for new and saved items, or for two kinds in one list.
Do: Read both shapes. Two pickers on one list have `"shared": true`.
Why: It was tried with a new item only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A dialog for a saved item read a value only the Add dialog has

The Feeds dialog showed the "Advanced" part (Only the main branch, a channel per event) when `webhook_of` said "webhook". It read only the Add dialog's source choice "github_hook", but a saved GitHub webhook feed is stored as "github" with `webhook: true`. So the "Change" dialog of every saved GitHub webhook feed hid the part. *Avoid:* a check that a dialog uses for new and saved items reads both shapes (the Add choice and the stored fields), and a unit test covers each. `tests/e2e/dashboard.js` adds a GitHub webhook feed, opens its "Change" dialog and fails when "Advanced" or "Only the main branch" is missing.

### An allowed channel showed as a number in the list of categories

Discord keeps the allowed channels and the allowed categories of an AutoMod rule in one list. Both pickers showed the whole list, and each knew only the names of its own kind, so the rest stood there as bare ids.
*Avoid:* give two pickers on one stored list `"shared": true` in the `Field`: each shows only its own kind, and a change writes the whole list.
*Check:* `tests/e2e/putback.js` (`exempt`: names in each list, and one entry taken off drops no other).
