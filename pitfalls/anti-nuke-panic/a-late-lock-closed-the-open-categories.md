# A late panic lock closed the whitelisted categories

Panic mode opened its whitelisted categories only in its start. When Discord was away then, the lock came later by a job, with no exemption, and members could not write in the categories that the settings keep open.

*Avoid:* what must stand before a step is done by everything that takes the step: `take_waited` opens the categories (`open_categories`) before it locks, as `start` does. Each entry is in the `panic_end` job before its call, and only one time, with the overwrite from before panic.

*Check:* the test `a_late_panic_lock_leaves_its_categories_open` (crates/bot/src/lifecycle_tests.rs).
