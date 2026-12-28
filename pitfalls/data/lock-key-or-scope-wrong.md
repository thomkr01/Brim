# A database lock was shared, missing or kept too long

When: You take an advisory lock, or count rows and then insert.
Do: Give each kind its own key (`hashtextextended('<kind>:' || id, 0)`). Compare and count in one statement or one locked transaction. End a try-lock transaction with an awaited commit or rollback.
Why: The bare id is the config lock, and a dropped transaction ends later than you think.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A count checked a cap, then a second statement inserted.

`token_create` counted live MCP tokens, then inserted in a separate statement: parallel requests at 9 tokens all saw room (up to 20 made against a cap of 10). `propose` (open MCP changes, each a DM to the owner) and message reports (10 per reporter an hour) had the same gap. A single `INSERT … SELECT … WHERE (SELECT count(*)) < n` does not help under READ COMMITTED: parallel statements do not see each other's uncommitted rows.
*Avoid:* count and insert in one transaction under `pg_advisory_xact_lock(hashtextextended('<kind>:' || key, 0))` (`mcp_tokens:` and `mcp_writes:` global, `reports:` per guild and reporter), taken right before the insert and never held across a Discord call. A unique index is enough when it already lets only one win (`appeals_one_open`). Already safe: appeals daily limit (unique open index); Raider List report cap, ticket numbers, config saves (locked); Ban Sync hourly cap (sequential jobs; an owner's import can overlap a share job by a few, left as is); in-memory caps (rescue claims, verification remakes, 2FA fails) check and push under one Mutex.

### A dropped sqlx transaction kept the push lock after the answer.

**A dropped sqlx transaction kept the push lock after the answer.**
sqlx only queues the ROLLBACK on drop; it runs when the pooled connection is returned in a spawned task, so the advisory lock (`lock`, `pg_try_advisory_xact_lock`) outlived the response and the next PUT or Push got "a push is running" (about 1 in 60 runs of `draft_is_saved_discarded_and_pushed_only_when_safe`).
*Avoid:* a transaction that holds an advisory lock which others try-lock ends with an awaited `rollback` or `commit` on every path before the answer, early returns included (`release` in `dashboard/src/channels.rs`; the whole push runs in one task that releases at the end). Drop is only the fallback for a cancelled request or dead process. Other `pg_advisory_xact_lock` users (`bot/settings`, `bot/tickets`, `dashboard/store.rs`, `core/cases.rs`) wait instead of trying, so a late ROLLBACK only delays them.

### A try limit was checked in one statement and counted in another.

MCP confirm compared the DM code in one UPDATE and counted a wrong code in a second, so parallel confirms all reached the compare before the count hit 3: about N guesses per change instead of 3. The cap was per change and a refused change frees its slot, so a token could loop propose and guess without end (each change DMs the owner).
*Avoid:* the compare and the count are one UPDATE with `attempts < MAX_TRIES` in its WHERE, so the row lock queues parallel guesses and no code is compared past the cap; a right code costs no try. A token that sends 9 wrong codes in 24 hours (three changes' worth, counted by `attempts`, so a change left to expire still counts; refused-only counting let two misses and an expiry escape) is revoked with its open changes closed (`revoke_if_guessing`); the claim UPDATE also needs a live token (a confirm already past the token check cannot run); the owner gets a DM and makes a new token to use MCP again (owner decision). Already atomic: dashboard 2FA (`auth::attempt`, one mutex), rescue claim (one mutex), job queue.

### Advisory locks on raw ids share one key space.

`report` locked the reporting owner's user id, then `add` locked the reported user's id, both as plain `pg_advisory_xact_lock(id)`. Owner A reporting B while B reports A took the two keys in opposite order: deadlock.
*Avoid:* give each kind of lock its own key, `pg_advisory_xact_lock(hashtextextended('<kind>:' || id, 0))` (as `raider_user:`, `raider_owner:`, `channel_drafts:`). Other raw locks (`cases::create`, ticket numbers, config saves) take one guild id per transaction, so they cannot cross.

### Case and ticket numbers took the config lock.

`cases::create` and `tickets::claim_number` locked `pg_advisory_xact_lock(guild_id)`, the same key as the config saves (`settings::locked`, dashboard `store.rs`), so they queued behind each other, and a numbering call inside a config transaction would deadlock. *Avoid:* the bare guild id is only the config lock; every other lock uses its own key, `hashtextextended('name:' || id, 0)`.

### Command rate limits were shared across servers.

`RateLimiter` and `command_uses` were keyed by (user, action), so a mod's uses in server A counted in server B and could quarantine them there. *Avoid:* key is (guild, user, action); `command_uses` has `guild_id` (migration 4005, nullable for a rollback); rows without a guild are skipped at the restart seed. Any per-user in-memory state must hold the guild in its key.

### Two proof adds at once both passed the limit.

The count was a subquery of the statement that locked the case row. The add that waited counted with its old snapshot and did not see the proof of the first one.
*Avoid:* lock first, then count in a second statement; test `two_adds_at_once_stay_at_the_proof_limit`.

### Two saves took a row lock and an advisory lock in opposite order.

A new schedule locked the message row and then the server's `message_rules` lock; a trigger save took them the other way round. Two admins at once deadlocked and one got a server error. *Avoid:* one order for every path that takes both: the row first. Test: `a_trigger_save_and_a_schedule_save_do_not_deadlock`.
