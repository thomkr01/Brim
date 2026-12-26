# A test failed because an earlier run left state

When: A browser or live test reads rows, messages or settings.
Do: Clear or seed what it reads at its start in `run.sh`. A live scenario cleans up after itself.
Why: The first run passes on an empty database.
Check: `tools/e2e-lint.mjs` for reads of the setup page; none for others.
Seen: tests.

## Cases

### A browser test passed alone and failed after the other checks

The command window check added its command list with `on conflict do nothing`. It passed alone on a fresh database. In `run.sh` an earlier seed had made the `bot_previews` row, so the list was never added. A local script that called the scripts one by one left out that seed, so it showed other failures than CI.

*Avoid:* a seed for a row that other steps also write merges into it (`do update set ... || excluded...`). For a local run of a browser check, use `tests/e2e/run.sh`, not a copy of some of its steps.
*Check:* `tests/e2e/run.sh` on a fresh database before the push.

### A second e2e run on the same database fails.

`tests/e2e/run.sh` clears only a few tables before `dashboard.js` runs. The first run leaves rows and settings behind (for example `message_tag_runs` and the log channels of the test server). A second run then reports "tag: built-in run result" with two rows and "log setup: every log type already has a channel". The code is not at fault. Run the e2e on a fresh database (for example `createdb e2e_test`, then `DATABASE_URL=.../e2e_test bash tests/e2e/run.sh`). CI starts with an empty database each time.

### A second e2e run on the same database found an old message.

`dashboard.js` finds its custom message by the name "e2e". `run.sh` cleared the sends, rules and stickies, but not the messages, so each run on the same database added one more "e2e" message. The Sent icon check then read the old rows and failed (`embeds: list shows no Sent icon`); on a fresh database it passed. CI starts with a fresh database, so only local re-runs hit it. *Avoid:* `run.sh` deletes the mock servers' messages before `dashboard.js`; a step that finds a row by name needs a clean table.

### A test read what an earlier test left

The setup test let the page read the rescue key, the Staff role and Discord's own settings from the real test server. The test of all write routes runs before it on the same database and makes a rescue key. With a key the page shows "Finish" and not "Skip for now", so the setup test passed on an empty database and failed after the others.

*Avoid:* a browser test answers each read that an earlier test can change, or stores the settings it needs first. In `tests/e2e/setup.js` these answers are in `SAVED`. Do not let the check accept both states: test each state with its own answer. Run a browser test in the order of `run.sh`, not only alone.

*Check:* `node tools/e2e-lint.mjs` (rule 7) fails when the setup page reads something that `setup.js` does not answer, also in a part from another file. The test itself fails on such a read too.

### Make scenarios clean up after themselves

**Make scenarios clean up after themselves** so they can run again (the old nuke scenario kicked the attacker bot every run).

### The browser test found no server after the unit tests ran on the same database.

The bot's start test marks every server it does not hold as left (`guild_left`). The e2e seeds were then hidden from the server list. *Avoid:* `tests/e2e/run.sh` clears `guild_left` for the two mock servers when it seeds them.
