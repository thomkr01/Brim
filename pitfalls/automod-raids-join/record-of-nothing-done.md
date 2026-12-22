# A record of an action that was not done counted as a punishment

Join Gate's test mode writes a row to `joingate_actions` with no punishment behind it. Other code read each row of that table as a punishment: `giveaways::flags` flagged the member in giveaways and forms, and the Statistics backfill counted a kick or a ban.

*Avoid:* before a table gets a new kind of row, search for every query that reads the table. A row for an action that was not done has its own mark (`giveaways::TEST_MODE`), and each reader that counts punishments leaves it out.

*Check:* the test `the_join_gate_test_mode_punishes_nobody` in `crates/bot/src/lifecycle_tests.rs`.
