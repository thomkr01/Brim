# A failed log post loaded a backup again

The `backup_load` job loaded the backup or the layout file and then posted the log. When only the post failed, the whole job failed and ran again. The second load put back what staff had changed after the first one.

*Avoid:* a job that changes a server does not fail for its report. The report is a job of its own (`load_log` in `crates/bot/src/scheduler.rs`), or its error is only written to the log of the bot.

*Check:* `a_failed_log_does_not_load_a_backup_again` (crates/bot/src/lifecycle_tests.rs).
