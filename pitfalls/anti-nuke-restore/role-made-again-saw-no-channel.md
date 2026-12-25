# A role that was made again saw no channel

Discord takes a deleted role out of every channel and sends no event for the channels. A nuke revert and a panic restore made the role again and gave its access only to the channels that they also made again. The channels that were still there kept nothing, so members with the new Member role saw nothing.
*Avoid:* `backup::give_back` puts the overwrites of a role that was made again on the channels that are still there. It gives no more than the role had when it was deleted (`live::Servers::had`), so a channel that staff closed since the backup stays closed. What a lock holds moves to the new role in `lockdown::relink_roles`, locked.
*Check:* `a_role_made_again_gets_its_channels_back` (an older backup, a channel lock, a hidden server).
