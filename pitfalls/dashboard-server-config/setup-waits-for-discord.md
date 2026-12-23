# A setup run gave up when Discord made it wait

A background run used the wait budget of a page load: 15 seconds and three tries in all for a call. A longer limit failed the step, and the text said to run setup again, which met the same limit.

*Avoid:* work that no page waits for runs in `discord::paced`: it waits as long as Discord says, writes until when in the row (`wait_until`), and ends at once when `Pace::halt` is set. It has no timeout of its own. Page loads keep the short budget. A run holds a database connection for its locks, so at most four go on at the same time (`SEATS`).

*Check:* the tests `a_run_waits_as_long_as_discord_says` and `stop_and_protection_end_a_run_at_once` (crates/dashboard/src/auto_setup/runs.rs).
