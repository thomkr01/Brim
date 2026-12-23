# A test read what an earlier test left

The setup test let the page read the rescue key, the Staff role and Discord's own settings from the real test server. The test of all write routes runs before it on the same database and makes a rescue key. With a key the page shows "Finish" and not "Skip for now", so the setup test passed on an empty database and failed after the others.

*Avoid:* a browser test answers each read that an earlier test can change, or stores the settings it needs first. In `tests/e2e/setup.js` these answers are in `SAVED`. Do not let the check accept both states: test each state with its own answer. Run a browser test in the order of `run.sh`, not only alone.

*Check:* `node tools/e2e-lint.mjs` (rule 7) fails when the setup page reads something that `setup.js` does not answer, also in a part from another file. The test itself fails on such a read too.
