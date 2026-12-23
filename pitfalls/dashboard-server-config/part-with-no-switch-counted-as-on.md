# Panic Mode counted as on while it was off

`overview::on` read a section without a field `enabled` as always on. Panic Mode has no such field: its trigger count or the heat trigger turns it on. So the result of a setup said that it works.

*Avoid:* ask `brim_core::sections::part_on` for a section whose `switch_keys` are not `enabled`.

*Check:* the test `panic_mode_counts_as_on_only_with_a_trigger` (crates/dashboard/src/auto_setup/runs.rs).
