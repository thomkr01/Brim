# A whitelisted category that did not answer stayed closed

Panic mode opens its whitelisted categories one time, before its lock. When Discord did not answer about one category and the lock worked, only Brim's own log knew it, and members could not write there until panic mode ended. A restart in the middle of the start had the same result.

*Avoid:* a part of a protection step that fails while the step goes on is saved, and a job finishes it. All whitelisted categories are in `closed` of the `panic_end` job before the first call, and only an opened one leaves the list. The job `panic_open` opens the rest. The lock is on then, so it counts what the lock took from its snapshot (`lock_targets`), not from the roles as they are now. The end of panic mode and an unlock by staff end the wait.

*Check:* the test `a_category_that_panic_could_not_open_opens_later` (crates/bot/src/lifecycle_tests.rs).
