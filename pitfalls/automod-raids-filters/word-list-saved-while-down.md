# A word list saved while Brim was down did not reach Discord

The keyword rule in Discord was synced only when Brim heard the notice of a save. A notice sent while Brim is down, or while its database connection is lost, is never repeated. The rule kept the old words until the next save.

*Avoid:* work that a save notice starts also runs when the listener starts or connects again (`App::catch_up_configs`). It is spread over servers, and it writes to Discord only what differs.

*Check:* the test `a_start_syncs_the_keyword_rule_only_when_it_differs` in `crates/bot/src/automod_tests.rs`.
