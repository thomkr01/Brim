# The lock against spam was tried only once

The lock for mention spam, the one at a strike number and the one of a Discord AutoMod rule had no job. When Discord did not answer the first read, nothing was saved, so nothing tried again, and only Brim's own log knew it.

The lock of a join raid had a job, but the job did not look if staff had unlocked meanwhile, so it locked the server again.

*Avoid:* a lock that no person waits for goes through `automod::auto_lock`: it tries at once and leaves the rest to its job. A job that locks passes its id (`For::Job`), so an unlock by staff ends the wait also when the worker had taken the job already. `automod::forget_waiting_locks` names the kind of each such job.

*Check:* the tests `a_spam_lock_waits_for_discord` and `a_raid_lock_ends_with_the_unlock_of_staff` (crates/bot/src/lockdown/exact_tests.rs).
