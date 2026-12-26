# A query read a whole table

When: You add a query for an event, a button press or a repeated job.
Do: Give it an index on what it filters, in the same migration. A frequent job gets a partial index that matches its WHERE. A prune of a large table deletes in batches.
Why: Test tables are small.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A 5-second job scanned the whole cases table.

`jobs::expire_cases` runs on every scheduler tick (5 s) with no index for `active AND expires_at < now`. *Avoid:* a job that runs often gets a partial index that matches its WHERE (migration 4004, `cases_expiring`).

### A lookup by Discord message id had no index.

`message_sends` is read by `posted_id` on every press of a saved message's menu or button (`msgmenu`, the sticky cleanup), but only `embed_id`, `guild_id` and `webhook_id` were indexed. *Avoid:* a table read from an interaction gets an index on the id the interaction carries, in the migration that adds the read (4039 adds `message_sends_posted`).

### Hourly prunes and the anti-nuke seed scanned whole tables, and the first prune deleted months in one statement.

The `action_log` and `mod_actions` prunes and `seed_windows` filter on `created_at` alone, but both indexes lead with `guild_id`. Unban and appeal checks filter `action_log` by guild and target, the dashboard bell `appeals` by user: no index either. *Avoid:* a query that filters on a column no index leads with gets one (migration 4009, plain `CREATE INDEX` because sqlx runs each migration in a transaction); a prune of a large table deletes in batches (`welcome::prune_batched`, 10,000 rows a statement).

### Member lookups on scheduled_jobs scanned the table, and fake report ids collided.

Every member update with "Remove Main Roles on TO" on ran a `payload->>'user'` DELETE with no index. Native AutoMod reports used seconds times 1000 plus a random byte as the message id, so blocks in one second hit the unique key and were lost. *Avoid:* migration 4006 indexes `(guild_id, kind, payload->>'user')`; a made-up key uses milliseconds plus 20 random bits.
