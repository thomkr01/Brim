# The verification channel or panel was missing, double or not new

When: You change who makes or posts the verification channel or its panel.
Do: One shape (`shapes::verification_body`) and one maker, under `setup_run::verification_lock`. Look up the stored id first. "Posted" needs a look at Discord. Put the quarantine role's entry on a new channel.
Why: The bot and the setup both make it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, joins and verification.

## Cases

### A run that went on after a restart had two verification channels

The run planned a verification channel. While the dashboard was down, a member joined and the bot made and saved one. The run went on with its plan and saved its own on top.

*Avoid:* the run holds `setup_run::verification_lock` until its save, and before the save it reads the settings again (`Run::take_over`): a channel saved meanwhile is the one that stays, and the one of the run is deleted.

*Check:* the test `there_is_one_verification_channel` (crates/dashboard/src/auto_setup/runs.rs).

### A verification panel that was deleted counted as posted

The bot notes the channel that has the Verify button and does not look again, so no save costs a call. When someone had deleted the message, a new setup posted none and called verification on, though nobody could verify.
*Avoid:* setup asks for a new look after its save (`setup_run::check_panel`) and calls verification on only when `setup_run::panel_in` is the saved channel. The bot also notes the message (`config_handled.verify_panel_message`) and posts it again when it is deleted (`time-limit-removed-who-could-not-verify.md`).
*Check:* `a_saved_channel_gets_its_panel_once` (the part after "Someone deleted the message").

### Members in quarantine did not see the new verification channel

Setup saves its settings at the end. Until then a channel it made is any new channel to the bot, which puts the full quarantine deny on it. Nothing put the verification shape back after the save, so members held at the join could not reach the button. And a channel that Brim made again after a delete had no entry for Brim itself: without Administrator Brim could not post there, as nobody may write in it.
*Avoid:* when the bot first sees a saved verification channel (`verify/panel.rs::ensure`) it also puts the quarantine role's entry right. Every way to make the channel takes Brim's and the quarantine role's entries from `shapes::verification_own`.
*Check:* `a_saved_channel_gets_its_panel_once`, `a_remade_channel_lets_brim_post`.

### Setup posted a second Verify button

Setup clears `verify_panel` to have the channel looked at again. The bot then read only the last 100 messages, so in a busy channel it did not find its own button.
*Avoid:* what is noted by id is looked up by id first. A search through the last messages is only for a note that was lost.
*Check:* `a_saved_channel_gets_its_panel_once`.

### The bot and the setup each made a verification channel

Verification was on without a channel, a setup run planned one, and a member joined before the run had saved: the bot made a second #verification, because its lock lives in the bot only. The settings pointed at the one of the setup, the other one stayed.
*Avoid:* whoever makes the first verification channel holds the database lock `setup_run::verification_lock` until the channel is saved, and reads the settings again after it got it. The bot does not wait for it: its own lock is one for all servers, and the next joiner looks again.
*Check:* `a_join_during_a_setup_makes_no_second_channel`.

### The verification panel came only with the first join

Setup made #verification and saved it, but the bot posted the panel only in a channel it had made itself. Until someone joined, #verification was empty: staff who opened it, and members who had to verify again, had no button.
*Avoid:* the channel has one shape (`shapes::verification_body`), used by setup and the bot. A save that names a verification channel posts the panel once (`verify/panel.rs::ensure`): under one lock, noted in `config_handled.verify_panel`, and not when the channel already holds a panel of Brim's.
*Check:* `a_saved_channel_gets_its_panel_once` (two saves, a restart and a join give one panel) and `the_verification_channel_is_made_whole`.
