# A verification panel that was deleted counted as posted

The bot notes the channel that has the Verify button and does not look again, so no save costs a call. When someone had deleted the message, a new setup posted none and called verification on, though nobody could verify.
*Avoid:* setup asks for a new look after its save (`setup_run::check_panel`) and calls verification on only when `setup_run::panel_in` is the saved channel.
*Check:* `a_saved_channel_gets_its_panel_once` (the part after "Someone deleted the message").
