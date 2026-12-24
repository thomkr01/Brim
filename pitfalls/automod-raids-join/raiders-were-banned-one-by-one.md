# A raid of 500 accounts was banned one by one

Discord answers one ban of a server at a time, in 0.3 to 2 seconds, so the last raiders stayed for minutes. Only 16 joins of a server work at the same time, and each kept its place until its ban was done. So even many bans at once never stood together.

Discord bans up to 200 people in one call, but a server gets only one such call in 5 seconds, and Brim needs Ban Members and Manage Server for it. The answer names who was not banned: no account, or banned already. When it banned nobody, the answer is 400 (code 500000). One call can take longer than the 10 seconds that other calls get.

*Avoid:* a ban of the Join Gate or of a raid goes through `bans::ban`. The bans that wait gather there and go together, and each caller gets the answer of its own person. Whom the call did not ban goes one by one, and each looks at `discord_health::refusing` when its turn comes: else hundreds that already wait would each get a refusal. Work that holds a turn and waits for others lends it out with `events::off_turn`. The call for many has 60 seconds (Brim patch in `vendor/twilight-http/src/client/mod.rs`).

*Check:* `crates/bot/src/bans/tests.rs`, and `a_wave_of_joins_is_banned_together` (lifecycle_tests.rs) with 300 joins at once.
