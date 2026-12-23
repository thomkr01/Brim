# The bot and the setup each made a verification channel

Verification was on without a channel, a setup run planned one, and a member joined before the run had saved: the bot made a second #verification, because its lock lives in the bot only. The settings pointed at the one of the setup, the other one stayed.
*Avoid:* whoever makes the first verification channel holds the database lock `setup_run::verification_lock` until the channel is saved, and reads the settings again after it got it. The bot does not wait for it: its own lock is one for all servers, and the next joiner looks again.
*Check:* `a_join_during_a_setup_makes_no_second_channel`.
