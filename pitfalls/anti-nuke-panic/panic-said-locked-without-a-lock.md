# Panic mode said that the server was locked when it was not

Panic mode took its lock once, at its start. When Discord did not answer the read of the roles or of Brim's member, nothing was saved, so no job knew of the lock: the error went only to the console, members could write until panic mode ended, and the log still said "The server has been locked down". The log also came when "Lock the server" was off. Root cause: the log followed the step, not the lock.

*Avoid:* a protection step that fails before it saves anything leaves a job that tries again (`panic_lock`), and a log that says something is on reads that it is on (`say_lock`). The part waits in `waits_role` or `waits_server` until panic takes it. The end of panic mode and an unlock by staff end the wait, also when there was no lock to lift yet.

*Check:* `panic_tries_a_lock_again_that_discord_did_not_answer`.
