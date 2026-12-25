# A failed log post loaded a backup again

The `backup_load` job loaded the backup and then posted the log. When only the post failed, the whole job failed and ran again. The second load put back what staff had changed after the first one. The load of a layout file had the same fault in its last step: when the compare of the server with the file failed, everything was loaded again. A load that was dropped or given up also kept its state, so the next file was refused for ever.

*Avoid:* a job that changes a server does not fail for its report. The report is a job of its own (`load_log` in `crates/bot/src/scheduler.rs`), or its error is only written to the log of the bot. A state that a job leaves behind blocks nothing when that job is gone (`LOAD_WAITS` in `crates/dashboard/src/layout_file.rs`).

An error after the last step is only ignored when every step went through. A load with a failed step never says that the server matches the file, because the compare does not see every part. A lock, panic mode or a nuke revert can start at any step, so a load asks for it again before each late step (`halt` in `crates/bot/src/backup.rs`), above all before it writes @everyone.

*Check:* `a_failed_log_does_not_load_a_backup_again` (crates/bot/src/lifecycle_tests.rs), the end of `a_file_from_one_server_loads_whole_onto_another` (crates/bot/src/layout_import.rs), and `a_stopped_load_does_not_block_the_next_file` (crates/dashboard/src/layout_file.rs).
