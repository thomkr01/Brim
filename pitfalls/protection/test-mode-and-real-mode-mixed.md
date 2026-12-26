# A test mode or a record of nothing done counted as real

When: You add a mode or a row for something that was not done.
Do: Keep its claims and counts apart. Before a table gets a new kind of row, search every query that reads the table.
Why: Readers thought that each row was a real action.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, joins and verification.

## Cases

### A record of an action that was not done counted as a punishment

Join Gate's test mode writes a row to `joingate_actions` with no punishment behind it. Other code read each row of that table as a punishment: `giveaways::flags` flagged the member in giveaways and forms, and the Statistics backfill counted a kick or a ban.

*Avoid:* before a table gets a new kind of row, search for every query that reads the table. A row for an action that was not done has its own mark (`giveaways::TEST_MODE`), and each reader that counts punishments leaves it out.

*Check:* the test `the_join_gate_test_mode_punishes_nobody` in `crates/bot/src/lifecycle_tests.rs`.

### What test mode only logged held back a real punishment

Auto Mod remembers which message it acted on, how hot a member is and how many pings they sent. Test mode used the same memory. After test mode was turned off, an edit of a message it had logged was deleted with no punishment, and pings from the test counted toward a real one.

A rare case stays: a harsher Join Gate retry can replace a pending raid retry before test mode goes on. Test mode then drops it, and the raid retry with it.

*Avoid:* a mode that does nothing keeps its claims apart (`ACTED` has a test mode part in its key), and the counts start fresh when it ends (`note_test_mode`). A new count in Auto Mod goes in `note_test_mode` too.

*Check:* the test `the_end_of_test_mode_starts_fresh` in `crates/bot/src/automod_tests.rs`.
