# A finished setup said that something was left

With verification turned off, the setup still ran the steps that need it. Their "not changed" became a fault that running the setup again could never solve.

*Avoid:* a step that belongs to a part which the person turned off is skipped, with no note.

*Check:* the test `a_part_turned_off_is_not_left_to_do` (crates/dashboard/src/auto_setup/runs.rs).
