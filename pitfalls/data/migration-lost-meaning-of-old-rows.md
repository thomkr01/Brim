# A new column or default gave old rows a wrong meaning

When: A migration changes a default, backfills a column or replaces a column.
Do: Move only rows that still hold the old default. Unknown counts as fresh. A copy trigger handles set, replace and clear, also after a rollback to the old version.
Why: Old rows were treated like new ones.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A column that replaces another goes stale after a rollback.

The new `embeds.message` replaces `embed`, and the new code still writes `embed` so the previous image works after a rollback. But the previous image edits only `embed`, so after a roll forward the readers took the old `message` and the edit was lost. *Avoid:* a trigger clears the new column when an update changes only the old one (`embeds_stale_message`), and readers fall back to the old column (`embeds::MSG`). Drop the trigger with the old column.

### A column with no backfill was read as never empty

`embeds.saved_at` came with no value for the rows of that time, and a rule save read `saved_at = updated_at` as true or false. For an old message the answer was NULL, so every rule save failed with a server error. *Avoid:* `coalesce(..., false)` on a comparison with a column that old rows do not have. *Test:* `a_rule_on_a_message_with_no_save_time_is_not_an_error`.

### A default change must not overwrite user choices.

*Avoid:* a migration that changes a default only moves rows that still hold the old default (600 → 60). Test it from an empty DB and from the old schema with data.

### A new "last activity" column backfilled from an old time makes a new idle rule act at once.

Backfilling `last_activity_at` from `opened_at` would have let auto-close shut every old open ticket when a server first turned it on, though staff wrote in them yesterday. *Avoid:* when a column starts tracking something not tracked before, backfill live rows with `now` (unknown counts as fresh), and only finished rows with the old time.

### The copy trigger for an old column only added.

The trigger that copies `cases.proof` written by an older image into `case_proofs` fired only for a new value, so a proof the older image cleared or replaced came back after the next update. *Avoid:* a trigger that mirrors an old column handles replace and clear as well as set, and has a test for each.
