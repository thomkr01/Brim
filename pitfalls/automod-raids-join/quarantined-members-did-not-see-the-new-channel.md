# Members in quarantine did not see the new verification channel

Setup saves its settings at the end. Until then a channel it made is any new channel to the bot, which puts the full quarantine deny on it. Nothing put the verification shape back after the save, so members held at the join could not reach the button. And a channel that Brim made again after a delete had no entry for Brim itself: without Administrator Brim could not post there, as nobody may write in it.
*Avoid:* when the bot first sees a saved verification channel (`verify/panel.rs::ensure`) it also puts the quarantine role's entry right. Every way to make the channel takes Brim's and the quarantine role's entries from `shapes::verification_own`.
*Check:* `a_saved_channel_gets_its_panel_once`, `a_remade_channel_lets_brim_post`.
