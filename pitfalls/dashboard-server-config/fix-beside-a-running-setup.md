# A Fix ran beside a running setup

The Overview offered Fix and Fix all while a setup worked on the same server. Both made the roles and channels that were still missing, so the server got two of them, and the setup stopped because the settings had changed under it.

*Avoid:* one writer at a time. `ops::fix_run` refuses while a setup runs or waits, and the score answer says so (`setup_running`), so the page offers no Fix. A new action that makes roles or channels asks the same. The page and the server ask one rule for "running", `auto_setup::goes`: with two limits the Overview refused every Fix for 13 minutes after the setup page called the run cut off.

*Check:* the test `no_fix_runs_while_a_setup_goes_on` (runs.rs).
