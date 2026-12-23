# The Overview did not name what Brim lacks for a lock

A lock takes only what Brim can give back. The list of permissions that the Overview checks had no Send Messages in Threads, no thread, poll, external app or voice permissions, so without Administrator a lock left them to the members and no row said it.

*Avoid:* each permission that a lock can take stands in `reach::BOT_NEEDS` or `reach::LOCK_NEEDS`. The second list gives a yellow row and never stops a setup.

*Check:* the last part of the test of `bot_access` in crates/dashboard/src/overview.rs: `SILENCE` and `VOICE` have no bit outside the two lists.
