# Log channels stayed outside after the Logs category was deleted

Setup made the Logs category again and moved only the ticket log into it. The other log channels stayed outside, and the step that sorts loose channels moved them into Text Channels, between the channels of the members.

*Avoid:* what holds for one channel of a group holds for the group. `sections::lost_logs` names every log channel that Brim made and that has no category; the setup, its count of loose channels, the Overview row and its Fix all ask it.

*Check:* the test `a_new_logs_category_gets_its_channels_back` (crates/dashboard/src/auto_setup/runs.rs).
