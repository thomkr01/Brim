# A restore did not carry a new id to every place

When: A role or channel is made again and gets a new id.
Do: Carry the id to locks, overwrites, settings and waiting jobs. Skip an entry whose old and new id are the same. Judge the new role as a lock would.
Why: Each user of the old id is in another table.
Check: the test `every_column_with_an_id_is_decided` (crates/bot/src/relink.rs) fails on a new column with a role or channel id until it says if a restore moves it.
Seen: restore and undo.

## Cases

### A channel that was made again left its repeating giveaway off

The delete of a channel switched its giveaway plans off. The restore gave each plan the new channel id, but the plan stayed off and no round started. *Avoid:* a move to a new id also ends what the delete switched off, and only that (`plans::relink_channel`), from the next time of the schedule. *Check:* `restores_deletes_and_lost_rights_reach_plans`.

### A Discard saved a channel twice in the layout

A Discard of Edit in Discord made a deleted channel again, and the layout save added it on top of the saved entry of the old id. The layout then showed a deleted channel for good, and putting it back made a second one. *Avoid:* a saved copy that takes a made channel reads `Item::was`: the old entry goes, and parents and server settings name the new id. Test: `a_channel_made_again_takes_the_place_of_the_old_one`.

### A layout load kept old ids and left channels open to quarantined members

Only the other rewrites ran `after_rewrite` and the quarantine pass, so a layout load left settings on deleted ids and channels with no quarantine deny. *Avoid:* a server rewrite runs inside `as_rewrite` and ends with `after_rewrite`. *Test:* `a_layout_load_moves_settings_and_keeps_quarantine_out`.

### A new Quarantine role did not reach the members who were held

The Quarantine role was deleted and the Fix made a new one. Only the settings got it, so the members in quarantine held no role that closed the channels, and the list still showed them as held. *Avoid:* a save with another Quarantine role queues `quarantine_role_move` (`antinuke::role_saved`), which gives it to each row of `quarantines`. *Check:* `a_new_quarantine_role_reaches_the_members_held`.

### A restore overwrote what the lock had saved

The id map of a restore also names each role that it found in its place, as an entry from the id to the same id. `relink_roles` took these for roles that were made again and saved their locked permissions over the ones from before the lock. After a nuke revert during a lock, the unlock gave @everyone and the main roles nothing back.
*Avoid:* a user of an id map skips the entries where the old id and the new id are the same.
*Check:* `a_role_made_again_gets_its_channels_back` compares the permissions of @everyone after the unlock.

### A restored channel left its feeds broken, and a giveaway kept an old ping role

A deleted channel marks its feeds as broken. A restore made the channel again and moved stickies, tickets and giveaways to the new id, but no feed: it posted nothing until staff picked the channel by hand. A giveaway moved its winner role and its rules, but not its ping roles.

*Avoid:* `relink` in crates/bot/src/relink.rs also calls `feeds::relink`, which moves each id of a feed and ends the fault that the deletion set. `relink_roles` of the giveaways replaces the id in the whole stored text, so a new field is included.

*Check:* `a_feed_follows_its_channel_through_a_restore`, `restores_deletes_and_lost_rights_reach_plans`.

### A role from before the lock came back open

A main role was deleted, then the server was locked, and then a restore made the role again. The lock did not know the role, so the role came back with the backup's permissions and members with it could write. `relink_roles` moved only the entries that a lock already had. A staff role that came back in the same way could not write during the lock.

*Avoid:* `relink_roles` also plans each new role that a lock does not know (`plan`), with the permissions as they are without the locks, and saves it in the snapshot before it changes the role. The unlock then gives it back.

*Check:* the test `a_role_made_again_during_a_lock_is_locked_too` (crates/bot/src/lockdown/exact_tests.rs).

### A role that was made again saw no channel

Discord takes a deleted role out of every channel and sends no event for the channels. A nuke revert and a panic restore made the role again and gave its access only to the channels that they also made again. The channels that were still there kept nothing, so members with the new Member role saw nothing.
*Avoid:* `backup::give_back` puts the overwrites of a role that was made again on the channels that are still there. It gives no more than the role had when it was deleted (`live::Servers::had`), so a channel that staff closed since the backup stays closed. What a lock holds moves to the new role in `lockdown::relink_roles`, locked.
*Check:* `a_role_made_again_gets_its_channels_back` (an older backup, a channel lock, a hidden server).

### A Staff role made again dropped out of the ticket ping lists

The Fix moved the alert lists to the new id but not `tickets.ping_roles` and the panels' lists, so new tickets pinged nobody for it. Forms, giveaways, triggers and saved messages kept the old id too, and the Fix of an Owner or Trusted Admin role moved nothing. *Avoid:* one walk over every list that may name the role (`each_list`, staff_role.rs) and one move of the saved rows (`brim_core::roles::move_in_rows`), which the bot uses after a restore. *Check:* `a_new_staff_role_takes_the_place_of_the_old_in_every_list`.

### An ended giveaway kept its old winner role and channel

Only running giveaways moved to the new ids. A redraw, or a draw that waited, gave the deleted role and posted in the deleted channel. *Avoid:* an ended row is still used: move it too (`relink_roles`, `move_ended`). *Check:* the test of `relink_roles` on the extras in crates/core/src/giveaways.rs.

### Sticky roles and waiting main role restores kept the old role id.

A role made again was not moved in `member_roles` or in `restore_main_roles` jobs, whose ids are JSON numbers that the text swap does not touch. The member never got the new role.
*Avoid:* every table and job that holds a role id has its line in `relink::given_roles`; test `a_relink_moves_sticky_roles_and_waiting_restores`.

### Trigger roles, winner roles and mentions in saved messages kept the old id

A role made again was not moved in the role list of a trigger, in the job that takes a winner role back, in a waiting sticky role, in the roles of a started verification, or in the text of a saved message.
*Avoid:* `relink::given_roles` for a table or job, `relink::texts` for a message.
*Check:* `a_relink_moves_triggers_winner_roles_and_texts`.
