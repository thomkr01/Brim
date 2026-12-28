# Two tasks did one thing at the same time

When: A press, event, job or draw can happen twice at once.
Do: Claim first with one atomic statement (`UPDATE … WHERE state = …` and one row) and act only when you got it. A later path still records what only it knows. Across processes take a Postgres lock. Hold no row lock during a Discord call.
Why: The state was read, then acted on, then written.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs, Message Builder.

## Cases

### A button read its state, acted, then marked it done.

The Raider List alert's Ban/Kick/Quarantine read `action = 'alert'`, ran the punishment and only then set the row. Two staff pressing at once both passed: two cases, DMs and mod logs, or a ban and a kick.
*Avoid:* claim first with `UPDATE ... WHERE action = 'alert'` and act only on `rows_affected == 1`; put the row back when nothing was done. Left as is: Ban Sync's Ban already claims first; appeals decide claims after the unban (safe to repeat; case and log come after the claim).

### A per-process flag does not stop a second writer.

Push guarded itself with a static `HashSet` of guilds, so a second dashboard process could push at once, and a draft PUT or DELETE during a push was overwritten by the push's write-back. A stale PUT after a push brought back `new-*` keys already created; the next push created them twice.
*Avoid:* hold a Postgres advisory lock for the whole run (`pg_try_advisory_xact_lock` in a transaction the run owns, so it is freed when the task ends or the process dies) and refuse other writers with 409 while held. Record keys a run has used up (`next`) and refuse them when they come back. Run the steps in `tokio::spawn` and await the handle, so a dropped request does not stop a run half way; log what will happen before the first step and the result after; record a failed save instead of returning with `?`.

### A record of "who did it" was lost to a race.

The dashboard marked copies as gone when Discord answered "Unknown Webhook" before the audit log entry came; the entry then found nothing to do and wrote no log. *Avoid:* when two paths can notice the same event, the later one fills in what it adds (here `hook_gone_by` and the log) instead of returning early on "already done".

### A winner could claim while the place was being drawn again.

The claim job read the expired place, then spent seconds on member checks; a Claim press in that time still saw an open deadline, said "You claimed", and the redraw then removed the place. *Avoid:* the job closes the claim in the same statement that reads it (`claim_due`, `claims_due`: `deadline = LEAST(deadline, now())`). Places that run out together are drawn again in one redraw (one post, not one per place). A new place number skips every place in use, also those handed out in the same save.

### Events run concurrently.

(#100)
`main.rs` spawns a task per event, so messages in flight after a trigger each added a strike; one burst could hit the strike cap and send several DMs, cases and logs.
*Avoid:* claim the punishment (`HeatState::claim`, one per 10 s). Anything that must happen once needs an atomic claim: `DELETE … RETURNING`, `WHERE status='open'`, `SKIP LOCKED`.

### Greying a dead button and a person's copy edit both wrote the same copy.

*Avoid:* both take the `message_sends` row lock and read the copy again under it.

### No row lock across Discord calls.

The Raider List lift held `SELECT … FOR UPDATE` on its action row while it unbanned, so a slow Discord held the lock for the HTTP timeout and a second run waited. The lock was only there to make the case and notice happen once, which a claim does without waiting.
*Avoid:* read without a lock, make the Discord call (it must be safe to repeat: the unban checks the ban is still the list's), then claim with `DELETE … ` and act on `rows_affected == 1`; only the claimer writes the case and log. A lift that gives up after its last try posts "Raider List removal failed" to the mod log (`raiders::lift_gave_up`). Left as is: `appeals` decide (a person's click).

`backup::track_created` also read the creator's level and the new object under its row lock. About 10 new roles at once then held every pool connection on the lock, and the holder could not get one for its read. *Avoid:* do every read before `begin`; test `a_new_role_is_read_before_the_backup_row_is_locked`.

### Temporary voice channels: a delete and a press ran at once and left access rows, or a channel got two owners.

Why: the owner pressed a button while the empty-channel job removed the channel; rows were read first and written after. How to avoid it: every change of owner or access is one statement guarded by the current row (`set_owner` takes `from`, `set_access` locks the channel row), the channel row is removed with one `DELETE ... RETURNING`, and `temp_voice_access` goes with it by `ON DELETE CASCADE`. A channel is made under a per-server lock so a join burst cannot pass the open-channel cap.

### Two presses of one button both acted.

Two moderators pressing Ban on one report both banned and a later press overwrote `handled_by`; two quick presses of a ticket DM's Send relayed twice. *Avoid:* claim before acting: an in-memory claim per report (`reports::Acting`, freed on drop) and `WHERE status='open'` on the close; the ticket prompt's delete is the claim (10008 means a press already took it). Build a drop guard only for a won claim (`then(|| ..)`, never `then_some(..)`): an eager guard for a lost claim drops at once, under the lock it re-takes (a deadlock), or removes the winner's entry. `t!enable`/`t!disable` flipped the state, so a repeated `disable` turned tickets on: a command named after a state sets that state.
