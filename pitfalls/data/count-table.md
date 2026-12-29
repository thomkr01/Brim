# A count row was slow or counted the wrong rows

When: You add a trigger or a query that keeps a count.
Do: Use a statement trigger with a transition table. Name which kinds of rows count.
Why: One row at a time is a lock at a time.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A count that each caller wrote missed the paths that went another way.

Lockdowns were counted after the lock call returned, so a lock that Discord or a restart cut off was never counted, and a later press or retry counted it again. A nuke revert was counted only with its report. *Avoid:* count at the step that happens once (the save of a lock, the claim of an unlock), with the cause carried in. Tests: `a_lock_and_its_unlock_count_once`, `a_later_revert_without_a_report_is_counted`.

### A row trigger that adds to one count row made a bulk insert never end.

The first forms stats trigger ran `stat_add` for each new response. Every row of one statement updated the same `stat_daily` row, so that row got one new version per row in the same transaction and each update was slower than the one before. The prune test inserts many responses at once and did not finish. *Avoid:* a trigger that adds to a count runs `FOR EACH STATEMENT` with a transition table, groups the rows and adds each count once (migration 4104). The `mod_actions` and `catch_hits` count triggers are per row; that is safe only because those tables get one row per statement.

### The "active servers" count counted every server.

`stats::fold` writes a `members_total` row into `stat_daily` for each server every hour, and `servers_active_30d` counted servers with any row there. Root cause: a level written by the fold itself looked like activity. *Avoid:* a count of "servers with activity" or a top list skips the level kinds (`members_total`, `servers_*`) and the plain member and server joins and leaves. The hourly members upsert also writes only when the value changed (`IS DISTINCT FROM`), or it rewrites a row per server every hour. The owner stats route keeps its answer for a minute, because it reads every server.
