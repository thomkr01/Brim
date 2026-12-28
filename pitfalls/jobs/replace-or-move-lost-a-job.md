# Queue, replace or move of a job lost or doubled work

When: You replace, move or "queue once" a job.
Do: Replace only where one job per server is the meaning. Move only rows that are not leased, else queue a new one. Queue once means "none waiting", not "none running".
Why: A running job looks like a waiting one.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A failed job waited out its lease before its next try.

A failed try left the row leased (Light 60 s, Heavy and Urgent 15 minutes), so a Discord hiccup in a panic start, a nuke revert or a backup load cost 15 minutes, and five tries about 75 minutes. Fix: `jobs::retry_in` (Urgent 2, 10, 30 s; others 10 s, 1, 5, 15 minutes) sets `locked_until` to the retry time in `settle`, and the worker is woken when it is up. A look that is not a failure (the `nuke_revert` guard while its run lives) uses `retry(.., counted = false)`, so it does not use up a try. A new job path must end through `settle`, never leave a failed row to its lease.

### A job moved to now still waited for its retry

"End panic" set only `run_at` of the `panic_end` job. A job that had failed kept `locked_until` up to 15 minutes ahead. *Avoid:* a move of a job also clears `locked_until`, `waiting` and `attempts` of a row that waits, and leaves a leased row alone. *Test:* `end_panic_now_does_not_wait_for_a_retry`.

### A job that waited for its retry did not count as pending

`locked_until` holds two things: the lease of a running job and the wait of a failed one. `enqueue_once` read both as "running" and made a second job, so the same work ran twice. A person who fixed the cause and saved also waited up to 15 minutes for the retry, or its saved place let it skip the members before that place.
*Avoid:* `scheduled_jobs.waiting` is true only between a failed try and the next claim. A new ask takes over the waiting job: from its first page, with all its tries, at the earlier of the two times. A query that asks "is it running" uses `NOT waiting` too.
*Check:* `a_waiting_retry_is_the_pending_job`.

### A lease does not say that a job runs.

The first Secure my account undo took `locked_until >= now()` as "running" and left those jobs alone. But `jobs::retry` and `retry_free` hold a failed job back with the same column, and a Channel Setup push that waits behind another person's push or behind protection holds a lease too (`channel_push::hold`). So a job waiting for its next try was reported as "running, no safe stop" and ran later, and a waiting push could be read as running, which stopped another person's push. Also `locked_until >= now()` is NULL for a row never claimed, so a `not claimed` test skipped every unclaimed row. *Avoid:* never read "runs now" from the lease. A push runs when `channel_drafts.pushing` is set and `push_state.job` names its row. To stop a claimed job from outside, mark it (`scheduled_jobs.undone`, migration 4271): `jobs::claim_in` never takes a marked row and deletes it once its lease ends. Wrap a nullable comparison in `coalesce` before you negate it.

### A move of a job that the scheduler holds is lost.

The scheduler leases a job, runs it, then deletes it by id. An update of `run_at` on the leased row (a shift of the end time, the end of a pause) changes a row that is deleted a moment later, so the giveaway never ended. *Avoid:* a move updates only unleased rows (`locked_until IS NULL OR locked_until < now()`) and queues a new job when it moved none. The job checks under the row lock that it is still due (`giveaways::end_due`): when the end moved later or the giveaway is paused, it waits and makes sure one other pending job exists.

### A new time did not reach a job that waited for its retry

`scheduled_jobs.waiting` was read by `enqueue_once` only. Every other query for "the pending job" still took a waiting retry for a running one: a new end time of a giveaway made a second end job, "End now" was answered with "it ends already", a timeout did not move the time limit to verify, and a stopped "give a role" run left its job.
*Avoid:* a query for the pending job says `(waiting OR locked_until IS NULL OR locked_until < now())`. One that moves the job also sets `locked_until = NULL, waiting = false, attempts = 0`, or the job still waits for the old retry time. Not so in `panic.rs` (`ends_later`, `resume`): an end of panic mode that waits for its retry has begun, so it is not pending there.
*Check:* `a_pause_holds_entries_and_the_draw_and_moves_the_end`, `a_waiting_retry_is_the_pending_job` (called by `claims_in_order_and_never_twice`).

### Replacing a job dropped a report that was due but not yet claimed.

A raid trigger called `jobs::replace`, which deletes every pending job of that kind in the guild, so a raid starting right after the last one deleted its report job before the scheduler took it. Join Raid's `raid_end` had the same pattern. An extended voice raid's end was also only in memory, so `restore` after a restart ended it early. *Avoid:* `replace` only where one job per guild is the meaning (`panic_end`, which cannot start again until its end job ran). A job per event uses `enqueue`; a job that re-queues itself enqueues too (finished after it returns). Write a moved deadline into its job (`voice_raid::extend`), and read `jobs::pending` in `run_at` order so a restore keeps the latest per guild.
