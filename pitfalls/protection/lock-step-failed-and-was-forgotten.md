# A lock step that failed was not finished

When: A lock, unlock or panic step can fail or be refused for a part.
Do: Go on past the failed part and name it. Save what is left and let one job finish it (`lock_job`, `automod::auto_lock`). An outage uses up no tries. Work that a later step needs is done by every way to that step.
Why: The run ended or gave up at the first refusal.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: panic mode and lockdown.

## Cases

### A failed lock job locked the server again after staff unlocked it

A lock that Discord cut off had two owners: its own `finish` job and the next try of the job that asked for it. `finish` completed the lock, staff unlocked the server, and then the next try found no lock and made a new one. In the same way the time of a raid went on a cut off lock that staff had made without an end.

*Avoid:* once the state of a piece of work is saved, one job owns the rest. A job that locks calls `lock_job`: it is done when its snapshot is saved, or when it meets a lock that is cut off. The timer is saved in the same transaction as the snapshot, and a caller's time never goes on a lock that this caller did not make.

*Check:* `a_lock_job_that_failed_halfway_never_locks_again`, `a_raid_gives_no_end_to_the_lock_of_staff`.

### A late panic lock closed the whitelisted categories

Panic mode opened its whitelisted categories only in its start. When Discord was away then, the lock came later by a job, with no exemption, and members could not write in the categories that the settings keep open.

*Avoid:* what must stand before a step is done by everything that takes the step: `take_waited` opens the categories (`open_categories`) before it locks, as `start` does. Each entry is in the `panic_end` job before its call, and only one time, with the overwrite from before panic.

*Check:* the test `a_late_panic_lock_leaves_its_categories_open` (crates/bot/src/lifecycle_tests.rs).

### A lock moved to a remade channel or role counted as done when Discord did not take it

The lock kept the state `locked`, so no job finished it. *Avoid:* `store::lock_cut` before the calls, `finish_later` on failure. *Test:* `a_moved_lock_that_discord_did_not_take_is_finished_later`.

### A whitelisted category that did not answer stayed closed

Panic mode opens its whitelisted categories one time, before its lock. When Discord did not answer about one category and the lock worked, only Brim's own log knew it, and members could not write there until panic mode ended. A restart in the middle of the start had the same result.

*Avoid:* a part of a protection step that fails while the step goes on is saved, and a job finishes it. All whitelisted categories are in `closed` of the `panic_end` job before the first call, and only an opened one leaves the list. The job `panic_open` opens the rest. The lock is on then, so it counts what the lock took from its snapshot (`lock_targets`), not from the roles as they are now. The end of panic mode and an unlock by staff end the wait.

*Check:* the test `a_category_that_panic_could_not_open_opens_later` (crates/bot/src/lifecycle_tests.rs).

### An outage used up the tries of an unlock

The scheduler counted each call that Discord did not answer as a failed try, and `lift` counted it as a refusal. After about 21 minutes the timed unlock, the end of panic mode and the `finish` job were given up, and the saved permissions were deleted: members stayed muted for good. The unban at the end of a timed ban was given up in the same way: the member stayed banned. The invite pause and #server-locked were not kept at all after a failed unlock.

*Avoid:* work that puts something back is given up only for a refusal. `scheduler::lifts` names the jobs that an outage never ends, and `lift` counts only what Discord refused. All that an unlock could not put back goes into `left_of`, `is_empty` and `take_over`: a new field of `Snapshot` that the unlock undoes must be in all three.

*Check:* `a_cause_for_staff_is_told_once_and_not_tried_again` (each kind of `lifts`), `an_outage_never_ends_an_unlock`, `an_unlock_tries_the_invites_and_the_notice_again`.

### One refused role left a lock half done

`apply` returned at the first role that failed. The other roles stayed open, and the retry of the job found the saved snapshot, took it for a lock that is on and did nothing. Only a restart finished it. The roles that a member gets back after a timeout stopped in the same way at a role that was deleted.

*Avoid:* a run of many steps goes on past one that fails and names what Discord refused (`refused_log`). A saved snapshot is no proof that the lock is on: `store::locking` tells which ones were cut off, and a new try of the same part, the job `lock` with `finish`, and the next start all finish it (`finish_cut`), from the snapshot alone (`lock_ops`).

*Check:* `one_failed_call_leaves_no_half_lock` fails each call of a lock in turn, once by a refusal and once by no answer. `one_role_that_fails_does_not_keep_the_others_from_the_member` does it for the roles after a timeout.

### Panic mode said that the server was locked when it was not

Panic mode took its lock once, at its start. When Discord did not answer the read of the roles or of Brim's member, nothing was saved, so no job knew of the lock: the error went only to the console, members could write until panic mode ended, and the log still said "The server has been locked down". The log also came when "Lock the server" was off. Root cause: the log followed the step, not the lock.

*Avoid:* a protection step that fails before it saves anything leaves a job that tries again (`panic_lock`), and a log that says something is on reads that it is on (`say_lock`). The part waits in `waits_role` or `waits_server` until panic takes it. The end of panic mode and an unlock by staff end the wait, also when there was no lock to lift yet.

*Check:* `panic_tries_a_lock_again_that_discord_did_not_answer`.

### The lock against spam was tried only once

The lock for mention spam, the one at a strike number and the one of a Discord AutoMod rule had no job. When Discord did not answer the first read, nothing was saved, so nothing tried again, and only Brim's own log knew it.

The lock of a join raid had a job, but the job did not look if staff had unlocked meanwhile, so it locked the server again.

*Avoid:* a lock that no person waits for goes through `automod::auto_lock`: it tries at once and leaves the rest to its job. A job that locks passes its id (`For::Job`), so an unlock by staff ends the wait also when the worker had taken the job already. `automod::forget_waiting_locks` names the kind of each such job.

*Check:* the tests `a_spam_lock_waits_for_discord` and `a_raid_lock_ends_with_the_unlock_of_staff` (crates/bot/src/lockdown/exact_tests.rs).
