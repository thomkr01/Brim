# A Keep that was offered was always refused

The button and the route each had a list of the rows that may be kept. "Channels outside a category" was only on the first. A Keep from an old page was also taken while the part was on, and hid the next time it went off.

*Avoid:* one list, by row id (`rowmodel::choice`). A Keep of a part that is off is stored only when the settings say it is off, read under the lock of the save.

*Check:* the tests `every_keep_that_is_offered_is_taken` and `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).
