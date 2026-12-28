# One failed step ended the run and named nothing

When: You write a test loop or a long browser test.
Do: Run parts with `part(failed, name, fn)` from `tests/e2e/settle.js`. Catch each call and fail with its name. Count your own requests against the request limit.
Why: The run stops at the first throw.
Check: `tools/e2e-lint.mjs` rule 9 fails a test file that collects fails and runs no step in `part`. The cases name their own tests.
Seen: tests.

## Cases

### A fail in the widths part lost the fails of the page sweep

`run.sh` ran the page sweep in the background and the widths part in front, in one subshell under `set -e`. A failed widths part ended the subshell before `wait`, so the log was printed while the sweep still ran and its fails were lost. *Avoid:* take the status with `|| o=$?` before each `wait`. Test: none; a small bash script with the same shape shows it.

### A timeout in the permit put-back hid the fails before it

The CI sweep failed once with a timeout: the Edit permit dialog showed no role chip. `putback.js` had no part, so the timeout ended the file before it printed the fails it had collected. The cause was not found: 35 local runs passed, also with slow answers and a slow CPU. A lead that is not proven: one of the two arrow keys before it was lost. Then the first row was the permit with no roles, and the dialog opened on it by place.
*Avoid:* `putback.js`, `pageload.js` and `update_bar.js` run their steps in `part` from `settle.js`, as `dashboard.js` does. The put-back test opens a permit by its name, and a check says the order after the two keys, so a lost key press is named.
*Check:* `tools/e2e-lint.mjs` rule 9. A dropped key press on purpose gives "two arrow keys gave the order Second, First, not First, Second".

### One dropped request ended the whole access matrix and named nothing

In CI the browser sweep failed with `FAIL matrix: crashed: page.evaluate: TypeError: Failed to fetch`. Page tests passed, the server log held no error, and the same code passed on the next commit. One thrown error ended the whole matrix loop and only the crash text was kept, so the dropped call among hundreds could not be named.
*Avoid:* a test loop that makes many calls catches the error of each call and fails with the call's own name (user, method, path), then goes on. A crash that names nothing is a finding nobody can follow up. The matrix in `tests/e2e/deep.js` does this. If the same route drops again, it is a real fault in that route, not the runner.

### One stuck step hid every check after it.

A step that timed out ended `dashboard.js`, so the first run of the v2.0.8 join showed one fail and the next run showed two more. *Avoid:* the checks after the page sweep run as parts (`part(name, fn)` in `dashboard.js`); a step that throws is listed as a fail of its part and the sweep goes on, so one run lists every fail. A new check goes into a part.

### The browser test ran into the dashboard's own request limit.

A session gets 40 API requests at once and 20 more each second (`auth.rs` BURST, RATE). `tests/e2e/dashboard.js` opens pages back to back; the case page steps added about 25 requests in under a second (each page load and change does `/config`, `/access`, the case and a member lookup), so on a fast run the next page (Logging) got 429 for `/config` and `/schema`, showed no channel dropdown and timed out. The page itself was not over the limit for a person, but it asked again for the name of a member who left, after every change. *Avoid:* the test counts its own API requests and `page.goto` waits exactly until the limit has room for a page load (no fixed sleep; the limit stays); new steps need nothing extra. A page that reloads data after a change does not repeat lookups that gave no answer (`asked` in `CasePage`).

### The runner's network changed during a page load.

One sweep (join channel-setup-panel) failed on `net::ERR_NETWORK_CHANGED`, a fault of the runner, not of the page. *Avoid:* the console checks of `dashboard.js` and `deep.js` note that error and do not count it; a page that then stays empty is still caught by the blank-page check.
