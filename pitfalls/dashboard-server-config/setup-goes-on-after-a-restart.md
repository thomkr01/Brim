# A restart in the middle of a setup left a half made server

The run lived in one task of the dashboard. A restart ended it, the page showed "cut off" after 15 minutes, and a second run made some channels again, because their ids were never saved.

*Avoid:* the row in `auto_setup_runs` holds the choices, the plan and each id Discord gave (`plan::Progress`), saved after every call. `auto_setup::go_on` claims a cut run with one UPDATE and goes on from there. A thing made just before the cut is found by name, type and category among those that were not there at the start (`Maker::lost`), also when only the answer of a call was lost. After every wait the run checks that the row is still its own. The kept data is emptied when the run ends. A new field of the plan needs `#[serde(default)]`, so a run cut by an update can still be read.

*Check:* the tests `a_run_cut_at_any_call_goes_on_and_makes_nothing_twice`, `a_lost_answer_makes_nothing_twice` and `one_server_is_never_set_up_twice_at_once` (crates/dashboard/src/auto_setup/runs.rs).
