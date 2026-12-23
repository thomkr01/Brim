# A heartbeat would outlive a run that panics

The heartbeat of a setup is a task of its own, ended by a line after the run. A panic never comes to that line, and dropping a `JoinHandle` does not end its task. The row would stay fresh, and block every Fix and every new setup until a restart.

*Avoid:* a helper task that says "this still runs" is held by a guard that aborts it on drop (`auto_setup::Beat`).

*Check:* the test `the_heartbeat_ends_with_a_run_that_panics` (crates/dashboard/src/auto_setup/runs.rs).
