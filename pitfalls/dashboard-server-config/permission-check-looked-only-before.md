# Brim lost a permission in the middle of the setup

The check before the start looked at what Brim may do now. A permission that only @everyone gives it is gone when the setup has emptied @everyone, so later changes were refused.

*Avoid:* without Administrator, compare each bit that the plan sets with what Brim holds before and after the plan (`auto_setup::blocks`). Discord also leaves out the channels that Brim cannot see then, which the setup says before it starts.

*Check:* the test `without_administrator_the_setup_says_what_it_needs` (crates/dashboard/src/auto_setup/runs.rs).
