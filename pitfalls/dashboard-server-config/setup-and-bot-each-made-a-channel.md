# A run that went on after a restart had two verification channels

The run planned a verification channel. While the dashboard was down, a member joined and the bot made and saved one. The run went on with its plan and saved its own on top.

*Avoid:* the run holds `setup_run::verification_lock` until its save, and before the save it reads the settings again (`Run::take_over`): a channel saved meanwhile is the one that stays, and the one of the run is deleted.

*Check:* the test `there_is_one_verification_channel` (crates/dashboard/src/auto_setup/runs.rs).
