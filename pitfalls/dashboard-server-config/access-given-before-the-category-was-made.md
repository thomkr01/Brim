# The staff could not see a new Logs category until the next setup

Setup let the staff into the Staff and Logs categories, and a later step made the Logs category again for the ticket log.

*Avoid:* a step that gives access to a set of channels runs after every step that can make one of them.

*Check:* the test `a_new_logs_category_lets_the_staff_in_at_once` (crates/dashboard/src/auto_setup/runs.rs).
