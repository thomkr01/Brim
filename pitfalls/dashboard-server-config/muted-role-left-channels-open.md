# A Muted role left the channels open to everyone

A channel with an entry for a role that is not Brim's counted as one with its own access, so setup did not close it. Most servers have a Muted role with such an entry in each channel, and all of them stayed open to people who did not verify.

*Avoid:* an entry that only denies lets nobody in, so it is no access of its own. The exception is a role that may not see the channel: the allow of the main role beats the deny of another role, so that channel stays as it is. Name each channel that stays open.

*Check:* the test `a_muted_role_leaves_no_channel_open`.
