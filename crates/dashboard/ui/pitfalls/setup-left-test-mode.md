# A finished setup said "is protected" while a part only logged

The setup turns a part on only when it has no saved value. A part saved in test mode (the action Log of the Golden channel or Join Raid) kept it through a finished setup run.

*Avoid:* the draft that starts the run takes every part that ends up on out of test mode (`end_test_mode`, setup.rs). A new test mode gets a line there.

*Check:* the UI tests `a_finished_setup_ends_*_test_mode` (setup.rs).
