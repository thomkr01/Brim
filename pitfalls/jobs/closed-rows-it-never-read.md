# A run marked rows that it had not read

When: A run marks rows as done, or writes a batch and clears it.
Do: Mark the ids that you read (`id = ANY($1)`). Clear a batch only after the write went through and the value did not change.
Why: A range also holds rows that came meanwhile.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A batched counter lost counts.

Entries were marked written before the write, and the size cap cleared counts that were never stored. *Avoid:* mark a batch as written only after the write succeeds and only if the value did not change meanwhile; on overflow drop only stored entries, and read a missing count back from the database before counting on.

### A run marked rows it never read.

`revert_actor` read the actor's rows, worked for seconds, then marked every row since `since` as reverted; what the nuker did meanwhile was marked too and never undone, not even by `/revert`.
*Avoid:* mark only the ids you read (`WHERE id = ANY($1)`). Never close work with a range condition when rows can arrive while it runs. Marking every id read is still too much: a failed inverse, an op the restore filters dropped and a deleted channel the backup did not recreate would be marked reverted and never retried. Mark a row only when its op ran (or its target was already gone): `antinuke::undone` for logged inverses, and `backup::recreate` returns the ids that exist again. The dashboard revert already marks per success.
