# The result of a setup said Verification was on while every channel was open

"Not known yet" counted as "works". After Stop during the wait for the members, or a refused last step, Verification stood on the list of what is on.

*Avoid:* a part counts as on only with proof that its last step is done (`auto_setup::verifies`).

*Check:* the test `verification_is_on_only_when_the_channels_are_closed` (crates/dashboard/src/auto_setup/runs.rs).
