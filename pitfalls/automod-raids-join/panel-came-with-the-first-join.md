# The verification panel came only with the first join

Setup made #verification and saved it, but the bot posted the panel only in a channel it had made itself. Until someone joined, #verification was empty: staff who opened it, and members who had to verify again, had no button.
*Avoid:* the channel has one shape (`shapes::verification_body`), used by setup and the bot. A save that names a verification channel posts the panel once (`verify/panel.rs::ensure`): under one lock, noted in `config_handled.verify_panel`, and not when the channel already holds a panel of Brim's.
*Check:* `a_saved_channel_gets_its_panel_once` (two saves, a restart and a join give one panel) and `the_verification_channel_is_made_whole`.
