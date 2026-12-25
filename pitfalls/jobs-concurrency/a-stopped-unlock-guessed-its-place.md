# A stopped unlock guessed how far it had come

An unlock that lost the database halfway had saved nothing about its steps. The rest was worked out from the live permissions: every role was put back a second time, so a permission that staff took meanwhile came back. A channel counted as locked only when its overwrite was exactly the one of the lock, so one more change by staff left it locked for ever. The rest of an older unlock also cleared the marks of panic mode's own lock.

*Avoid:* work of many steps notes each step when it is done (`Rest::note` in `lift`), and keeps the newest state in memory when the database takes no notes (`UNSAVED`). To put something back beside changes of others, change only your own bits (`Snapshot::keep_locked`). What ends timers and marks belongs to the first unlock of a lock, never to its rest (`is_left`). A new field of `Snapshot` that an unlock puts back gets a place in `is_empty`, `take_over` and `lift`.

*Check:* `an_unlock_without_its_database_puts_nothing_back_twice`, `a_dead_unlock_does_no_noted_step_again`, `a_stopped_unlock_keeps_what_staff_changed`, `a_stopped_rest_leaves_panic_its_lock` (crates/bot/src/lockdown/exact_tests.rs) and `a_stopped_unlock_takes_back_only_its_own_bits` (crates/automod/src/lockdown.rs).
