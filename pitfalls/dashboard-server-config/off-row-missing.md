# Three protections were off and the Overview said nothing

Auto Mod, the Raider List and Panic Mode had no Overview row while they were off, so a server without them looked complete. Another list of the parts, for the score, read only `enabled`, which Panic Mode does not have.

*Avoid:* a new protection goes into `security::MODULES` and `sections::OFF_ROWS`. Whether it is on is asked with `sections::part_on`, never with `enabled` (`push/live.rs::modules`).

*Check:* `a_protection_that_is_off_is_told` (crates/core), `a_part_turned_off_in_the_setup_is_no_fault` (runs.rs).
