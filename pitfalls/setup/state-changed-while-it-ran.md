# A setup or Fix wrote with a state that was old

When: A setup, Fix or run waits, stops or goes on after a restart.
Do: One writer at a time (`ops::fix_run`). A run that lost its row writes nothing. Read again right before a change that takes something away. Keep the choices, plan and made ids in the row. Refuse a block before the first change.
Why: A check at the start does not hold after a wait.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A Fix ran beside a running setup

The Overview offered Fix and Fix all while a setup worked on the same server. Both made the roles and channels that were still missing, so the server got two of them, and the setup stopped because the settings had changed under it.

*Avoid:* one writer at a time. `ops::fix_run` refuses while a setup runs or waits, and the score answer says so (`setup_running`), so the page offers no Fix. A new action that makes roles or channels asks the same. The page and the server ask one rule for "running", `auto_setup::goes`: with two limits the Overview refused every Fix for 13 minutes after the setup page called the run cut off.

*Check:* the test `no_fix_runs_while_a_setup_goes_on` (runs.rs).

### A lock on one channel stopped the setup at its last step

`protect::why` leaves out a lock on one channel, because it is no lock of the server. The last step of the setup counts every lock. So the check said nothing, the setup made everything, and only then it stopped.

*Avoid:* what the last step refuses is a block before the first change, with one thing to do (`channel_access::held_channels`).

*Check:* the test `a_locked_channel_is_said_before_the_first_change` (crates/dashboard/src/auto_setup/runs.rs).

### A restart in the middle of a setup left a half made server

The run lived in one task of the dashboard. A restart ended it, the page showed "cut off" after 15 minutes, and a second run made some channels again, because their ids were never saved.

*Avoid:* the row in `auto_setup_runs` holds the choices, the plan and each id Discord gave (`plan::Progress`), saved after every call. `auto_setup::go_on` claims a cut run with one UPDATE and goes on from there. A thing made just before the cut is found by name, type and category among those that were not there at the start (`Maker::lost`), also when only the answer of a call was lost. After every wait the run checks that the row is still its own. The kept data is emptied when the run ends. A new field of the plan needs `#[serde(default)]`, so a run cut by an update can still be read.

*Check:* the tests `a_run_cut_at_any_call_goes_on_and_makes_nothing_twice`, `a_lost_answer_makes_nothing_twice` and `one_server_is_never_set_up_twice_at_once` (crates/dashboard/src/auto_setup/runs.rs).

### A setup run gave up when Discord made it wait

A background run used the wait budget of a page load: 15 seconds and three tries in all for a call. A longer limit failed the step, and the text said to run setup again, which met the same limit.

*Avoid:* work that no page waits for runs in `discord::paced`: it waits as long as Discord says, writes until when in the row (`wait_until`), and ends at once when `Pace::halt` is set. It has no timeout of its own. Page loads keep the short budget. A run holds a database connection for its locks, so at most four go on at the same time (`SEATS`).

*Check:* the tests `a_run_waits_as_long_as_discord_says` and `stop_and_protection_end_a_run_at_once` (crates/dashboard/src/auto_setup/runs.rs).

### A setup that lost its place took back the question of the next one

A setup that goes on after a break gets the row of the old run. When the old run still lived, it saw that a second later and cleaned up: it took back the question for the Verify button, which was the question of the new run by then. The bot posted no button and Verification stayed off.

*Avoid:* a run that lost its row (`LOST`) writes nothing more, also no cleanup. The stand-in bot of the tests does as the bot: it takes a job before it does the work, and it does not touch its note when nobody asks.

*Check:* the test `verification_waits_for_its_button`, and `a_run_cut_at_any_call_goes_on_and_makes_nothing_twice` beside busy loops.

### The setup finished with what was true hours before

A setup plans once, saves, and then waits until the members have their role, which can take hours. After that it hid the channels and emptied @everyone as planned, also when verification was turned off meanwhile, when the person who started it had lost their access, or when the call that gives those permissions to the Member role had failed. Members then lost what nobody gave them back.

*Avoid:* right before a change that takes something from members, look again: the access of the starter, the settings, and what @everyone may do now (`auto_setup.rs::fits`). @everyone loses only the difference the plan made (`plan.rs::everyone_loses`), and nothing when a role edit of the plan failed. Other bots get what @everyone gave them on their own role first.

*Check:* the tests `a_change_of_mind_during_the_wait_leaves_the_channels_open`, `everyone_keeps_its_permissions_when_a_role_did_not_get_them` and `other_bots_keep_what_everyone_gave_them`.
