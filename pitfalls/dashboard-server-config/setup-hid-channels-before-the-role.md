# Setup hid the channels from the members who were already there

Setup saved the settings and hid the channels at once. The bot gives the members their role one by one, which takes long on a big server. Until then they saw nothing but the verification channel, and with the bot away or its role too low it stayed so.

*Avoid:* after the save the run asks the bot for the pass and waits for it (`Run::bot_ready`, `brim_core::verify_pass`), and also until the Verify button is there (`setup_run::panel_in`). The changes that take something from @everyone are `late` and go out only then. When the bot does not answer or Discord refuses, `Changes::stay_open` takes them out and `left` says why. A verification that begins again clears the note of the older pass (`verify_pass::begin`), or the new role would count as given.

*Check:* the tests `the_members_get_the_role_before_a_channel_is_hidden` and `without_the_role_no_channel_is_hidden` (crates/dashboard/src/auto_setup/runs.rs).
