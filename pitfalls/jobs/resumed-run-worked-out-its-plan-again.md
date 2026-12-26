# A resumed run read its plan from the state it had changed

When: A run can stop half way and go on later.
Do: Store each decision that comes from the old state before the first step. Go on only with steps that the stored state can undo. A run checks that the push or lock is its own.
Why: The plan was made again from a half-changed server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A backup load during a Channel Setup push was undone when the push went on (2026-12-09).

The push only paused while the `backup_load` job existed. After the load it planned its draft again and put the changes back over the restored server. *Avoid:* `backup::restore` calls `channel_push::after_load`, which cancels and names every change of a waiting or running push that touches a channel or role that existed; new channels and roles still go. The Discord `backups load` now queues the same job, so the push and the dashboard see it.

### A resumable run read its intent from the state it was changing.

Channel Setup Push decided "this channel follows its category" from live Discord. Once the category's overwrites were pushed and a child's step failed, the child no longer looked synced, read as an exception on the next push, and stayed public.
*Avoid:* a run resumed by recomputing a diff stores every decision derived from the old state before its first step (Push writes `reset` into the draft for each follower), and stops at the first failed step instead of running the rest (deletes included) against a half-changed server.

### A resumed lock stripped roles it could not give back (2026-12-09, B5).

`lockdown::resume` planned the lock again from the live server and kept only the channel steps of the saved snapshot. A role made or changed while Brim was down was stripped, and the unlock, which gives back only what the snapshot holds, never gave it back. *Avoid:* a resumed run keeps only the steps its saved state can undo: role steps only for roles in `role_perms`.

### A waiting push could run the push before it, and a stopped push could wake and send again (2026-12-05, before it landed).

The heavy lane runs one job of a server at a time only while that job is in memory. A push that gives its place back for later (a pause, a Discord wait, its 3-minute slice) is not, so the server's next push job was claimed meanwhile. That job found a push being sent and sent it under its own names; then its own push was never sent, and its drop or failure ended the other push. A stopped push kept its job row: when it woke after a newer push, it took the draft again. *Avoid:* `run::take` says whether the push is this job's (`push_state.job`); a job that does not own it waits (`Held`) and never ends it (`end_job`, `run::owns`). Stop deletes the stopped push's job with the waiting one. The bot checks the payload as taken, not as claimed: an edit can add its editor between the two.
