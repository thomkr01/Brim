# The Update page kept the error of a run that no longer applied

The Update page showed the newest row of `update_runs`, whatever its age. After a failed update the version was installed with the server command, and a newer release came out. The page still showed the old red error and steps under the new offer, because nothing told the page that the failed run was over.

*Avoid:* a failed or rolled back run shows only until its build runs or a release published after the run is on offer (`failed_and_past` in `crates/dashboard/src/update.rs`). Done, queued and running runs always show.

*Check:* the unit test `a_failed_run_shows_only_until_its_build_runs_or_a_newer_release_is_out` in `crates/dashboard/src/update.rs`.
