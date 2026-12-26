# Work at a raid was done one by one or under a shared lock

When: You add work to a join, or punish many accounts.
Do: Send bans through `bans::ban`, which groups them. Count in plain arrays under a shared lock, and measure with 500 accounts.
Why: It was tried with one join.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, joins and verification.

## Cases

### A raid of 500 accounts was banned one by one

Discord answers one ban of a server at a time, in 0.3 to 2 seconds, so the last raiders stayed for minutes. Only 16 joins of a server work at the same time, and each kept its place until its ban was done. So even many bans at once never stood together.

Discord bans up to 200 people in one call, but a server gets only one such call in 5 seconds, and Brim needs Ban Members and Manage Server for it. The answer names who was not banned: no account, or banned already. When it banned nobody, the answer is 400 (code 500000). One call can take longer than the 10 seconds that other calls get.

*Avoid:* a ban of the Join Gate or of a raid goes through `bans::ban`. The bans that wait gather there and go together, and each caller gets the answer of its own person. Whom the call did not ban goes one by one, and each looks at `discord_health::refusing` when its turn comes: else hundreds that already wait would each get a refusal. Work that holds a turn and waits for others lends it out with `events::off_turn`. The call for many has 60 seconds (Brim patch in `vendor/twilight-http/src/client/mod.rs`).

*Check:* `crates/bot/src/bans/tests.rs`, and `a_wave_of_joins_is_banned_together` (lifecycle_tests.rs) with 300 joins at once.

### Each join on a busy server cost half a millisecond under a shared lock

The ID flag put every join of the window in hash tables again at each join. With 5,000 joins in the window that took about 0.4 ms in a release build, while the raid lock that all servers share was held, and the test of a busy server ran 90 seconds.

*Avoid:* work under a shared lock is counted in plain arrays, not in hash tables: `farm_ids` counts the accounts by day in one array and adds them up once (0.09 ms). Measure at `MAX_JOINS`.

*Check:* `a_busy_server_has_no_raid_and_a_small_batch_is_caught` ends in about 4 seconds in a debug build.

### Spam similarity was slow under the lock every server shares.

`check_message` holds `app.heat` while `heat` compares a message with up to 5 earlier ones (500x500 Levenshtein each), so a long-message spam raid slowed automod in every server. Moving the comparison out of the lock fails: two messages of one member run in parallel and each must see the other in the history, or a burst of copies is missed. *Avoid:* keep the read, score and remember under one lock; make the score cheap. `best_similarity` returns 1.0 for an identical text and skips a comparison whose length gap already caps it below the best so far.

### The raid ID-farm check was quadratic under the raid lock.

`flagged` searched a `Vec` of farm ids per joiner and `farm_ids` compared every bucket with every other (about 25 million steps per join for a farm of 5000), under `app.raids`, which every server shares. *Avoid:* `farm_ids` returns a `HashSet` and counts each bucket's margin with sorted buckets and prefix sums. Scanning every bucket when the margin spans more buckets than exist stays quadratic, and nothing caps that (`id_margin_ms` of a year at Hour granularity). Work under a shared lock stays near linear in its input, whatever a setting says.
