# Setup posted a second Verify button

Setup clears `verify_panel` to have the channel looked at again. The bot then read only the last 100 messages, so in a busy channel it did not find its own button.
*Avoid:* what is noted by id is looked up by id first. A search through the last messages is only for a note that was lost.
*Check:* `a_saved_channel_gets_its_panel_once`.
