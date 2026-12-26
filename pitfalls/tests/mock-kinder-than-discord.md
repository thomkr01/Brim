# A test passed because the mock was kinder than Discord

When: You add a route to the Discord mock, or a test reads something that is outside Brim.
Do: Make the mock do what Discord does, first. A failure switch comes before each arm of its route. Each made thing gets its own id. A test asks no outside service.
Why: The mock answers what the code hopes for.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests.

## Cases

### A body-less DELETE was refused and a soft call hid it.

`live.py`'s `call` sends `Content-Type: application/json` on every request; `DELETE /guilds/{g}/bans/{u}` with no body got 400 (50109), and `soft=True` turned that into None, so cleanup left the user banned. *Avoid:* `call` sends `{}` on a DELETE without a body; a soft call is for an expected 404, not every 4xx.

### A mock let a timeout succeed while member edits failed.

The timeout arm came before the `fail_member_edit` arm, so a test of a failed timeout passed against a mock kinder than Discord. *Avoid:* a failure flag arm comes before every arm for the same route.

### A mock was kinder than Discord, and a test passed only because of it.

The Ban Sync mock's ban PUT replaced the reason, but Discord keeps the first ban's reason (and writes no audit entry) when a banned user is banned again, so `a_synced_ban_replaces_a_shorter_local_temp_ban` passed. *Avoid:* when a live run shows Discord behaving differently, fix the mock first (the mock PUT, in `test_support.rs`, keeps an existing reason) and re-run the tests that touch it. The code fix is under "A second ban keeps the first ban's reason" (see "A softban of an id that was already banned unbanned it").

### The browser sweep read the real release list

The Update page asked GitHub for the releases in the sweep too. Its rows came and went between runs of the same code, so a run passed once and failed the next time.

*Avoid:* a test asks no outside service. `BRIM_GITHUB_API` points the dashboard at the mock (`tests/e2e/mock_github.py`); it takes a `127.0.0.1` address only, so no server can be moved to another source of releases.

*Check:* the test `only_a_local_mock_replaces_github` in `crates/core/src/release.rs`.

### The mock let everything through

Setup passed every test and failed on the first real new server. The mock Discord of the tests answered every write with success, kept nothing and never limited a call. So a test could not see that Discord copies the permissions of @everyone into a role made without them, that it refuses a place at or above the bot's own raw position, that one list may move one channel to another category, or that many reads use up the rate limit.
*Avoid:* test code that makes or changes roles, channels or members against the strict mock (`crates/dashboard/src/strict_discord.rs`, or `Live` in the bot's `test_support.rs`), never against a mock that answers success to all. When the real Discord refuses something, add that rule to `tests/e2e/strict/rules.py` or `guild.py` first, with its page of the docs, see the test fail, and then fix the code. A rule the docs do not give is marked as an assumption there.
*Check:* `tests/e2e/strict/test_strict.py` (run by `tests/e2e/run.sh`), `the_dashboard_client_meets_a_strict_discord` and `the_mock_refuses_what_discord_refuses`.
