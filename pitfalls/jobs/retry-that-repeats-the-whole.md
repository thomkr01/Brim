# A job did its work again because a later part failed

When: A job has several steps, or tells its result at the end.
Do: Note each step when it is done. The report is a job of its own. A cause that only staff can end is not tried again (`http_err::needs_staff`).
Why: The try covers the whole job.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A cause that only staff can end was tried and posted again and again

A job that failed for a missing permission, or for a role or channel that was gone, used all its tries. The next start, save or timer queued the same work again, which gave up again and made the same red post, for days. Root cause: the scheduler treated a refusal like an outage, and nothing remembered that staff had been told.
*Avoid:* `http_err::needs_staff` ends such a job at its first try (urgent work and `jobs::PROTECT` still try again). `job_words::gave_up` keeps the job and answers if staff know it: work for the whole server with the same cause is one post (for other work see `told-once-hid-a-new-failure.md`). `job_words::solved` forgets it when the work is done, so the cause is news when it comes back. Work that ends without an error while it stands still calls `solved` itself.
*Check:* `a_cause_for_staff_is_told_once_and_not_tried_again` (lifecycle_tests.rs) and `a_dangerous_role_is_told_once_and_tried_again_when_it_changes` (way_in_tests.rs).

### A failed log post loaded a backup again

The `backup_load` job loaded the backup and then posted the log. When only the post failed, the whole job failed and ran again. The second load put back what staff had changed after the first one. The load of a layout file had the same fault in its last step: when the compare of the server with the file failed, everything was loaded again. A load that was dropped or given up also kept its state, so the next file was refused for ever.

*Avoid:* a job that changes a server does not fail for its report. The report is a job of its own (`load_log` in `crates/bot/src/scheduler.rs`), or its error is only written to the log of the bot. A state that a job leaves behind blocks nothing when that job is gone (`LOAD_WAITS` in `crates/dashboard/src/layout_file.rs`).

An error after the last step is only ignored when every step went through. A load with a failed step never says that the server matches the file, because the compare does not see every part. A lock, panic mode or a nuke revert can start at any step, so a load asks for it again before each late step (`halt` in `crates/bot/src/backup.rs`), above all before it writes @everyone.

*Check:* `a_failed_log_does_not_load_a_backup_again` (crates/bot/src/lifecycle_tests.rs), the end of `a_file_from_one_server_loads_whole_onto_another` (crates/bot/src/layout_import.rs), and `a_stopped_load_does_not_block_the_next_file` (crates/dashboard/src/layout_file.rs).

### A run that failed part way reported nothing

The revert marked each row as it undid it, and returned an error without its counts. The next try read only the open rows, so History named fewer actions than Brim undid.
*Avoid:* the counts live outside the step that can fail, and the part that is done is reported before the error goes up.
*Check:* `a_run_that_fails_part_way_reports_the_rows_it_undid` (crates/bot/src/revert_rows.rs).

### A stopped unlock guessed how far it had come

An unlock that lost the database halfway had saved nothing about its steps. The rest was worked out from the live permissions: every role was put back a second time, so a permission that staff took meanwhile came back. A channel counted as locked only when its overwrite was exactly the one of the lock, so one more change by staff left it locked for ever. The rest of an older unlock also cleared the marks of panic mode's own lock.

*Avoid:* work of many steps notes each step when it is done (`Rest::note` in `lift`), and keeps the newest state in memory when the database takes no notes (`UNSAVED`). To put something back beside changes of others, change only your own bits (`Snapshot::keep_locked`). What ends timers and marks belongs to the first unlock of a lock, never to its rest (`is_left`). A new field of `Snapshot` that an unlock puts back gets a place in `is_empty`, `take_over` and `lift`.

*Check:* `an_unlock_without_its_database_puts_nothing_back_twice`, `a_dead_unlock_does_no_noted_step_again`, `a_stopped_unlock_keeps_what_staff_changed`, `a_stopped_rest_leaves_panic_its_lock` (crates/bot/src/lockdown/exact_tests.rs) and `a_stopped_unlock_takes_back_only_its_own_bits` (crates/automod/src/lockdown.rs).
