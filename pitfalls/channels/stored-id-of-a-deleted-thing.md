# A stored role or channel id pointed at something deleted

When: Code uses a role or channel id from the config or the database.
Do: Check it against Discord's list first (`channel_access::alive`, `live_staff`). Give a missing channel an Overview row with a fix. A check looks at all roles that must be there.
Why: "The list is not empty" was read as "it is there".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, jobs, tickets.

## Cases

### A channel lock did not follow a channel that a restore made again (2026-12-09).

A restore makes a deleted channel again with a new id and the backup's overwrites. The channel lock still pointed at the old id, so the new channel was open and the unlock touched a channel that was gone. *Avoid:* after a restore or recreate, `lockdown::relink_channels` moves each channel lock and its timed unlock to the new id (`store::move_lock`) and locks the new channel; the prior state is the new channel's own overwrites.

### A channel made again did not move the create channel of open temporary channels.

`temp_voice_channels.creator_id` is a channel id. A restore made the create channel again, the row kept the old id, and Unlock or Show then built the rights from nothing: every role overwrite was lost. The test that lists the id columns did not match the name. *Avoid:* `relink` moves it, and `relink::tests::every_column_with_an_id_is_decided` now asks about every `_id` column that is not a known person, message or row name.

### A channel made again did not move the form that held it.

A restore left `forms.channel_id` on the old id because the post in it was gone. The job then posted to the deleted channel, and the Overview Fix made a second one. *Avoid:* a column a job works on moves, also when the message in the channel is lost: `forms::moved` takes the new id, forgets the post and queues the job. Test: `a_relink_moves_the_channel_of_a_form`.

### A channel set up for an old main role kept current members out, and nothing saw it.

Information was made while the saved main role was one deleted in Discord; the Member role came later. Information denied @everyone View and let in no current role, and `info_overwrites` returned nothing once @everyone was denied, so the Overview row, its Fix and Auto Setup all left it hidden. The verification channel had the gap the other way: made before the Member role existed, verified members kept seeing it, and the wizard's "Setup channel" reused it without its overwrites.
*Avoid:* a check of a channel Brim owns tests every role it must hold, not only whether @everyone is kept out; a reused channel gets the overwrites a new one would. `info_overwrites` (main roles get View and History, lose Send and threads unless allowed) and `verify_overwrites` (each role verification gives is denied View) are used by Auto Setup, the wizard, the Overview row and its Fix. The catch channel already merges current main roles (`catch_overwrites`); open channels stay skipped when @everyone is denied and no main role is let in (that is how a private channel looks). The ticket log channel moves into Logs when elsewhere (`logs_back`, Overview row "Ticket log not with the other logs").

### A channel that Discard made again took no settings.

Discard of Edit in Discord puts deleted channels back with a Channel Setup push. Only restores and reverts moved ids, so feeds, giveaways and settings kept the dead ones. *Avoid:* every path that makes a deleted thing again moves its id: the draft item names the old channel (`was`) and keeps it when a push stops, and the bot calls `relink::made_again` once the channel is there. Test: `a_channel_that_discard_makes_again_takes_the_settings`.

### A deleted catch channel stayed set, and every save logged a failed warning post.

Nothing noticed a catch channel deleted in Discord: no Overview row and no fix, and `catch::post_notice` (run after each save) logged "404 Unknown Channel" each time. *Avoid:* a stored channel Brim depends on gets an Overview row when it is gone (`catch_gone_check`), with a fix that makes it again in the shape Auto Setup makes (`sections::make_catch`, shared with the catch setup button); background posts into a gone channel return quietly and leave the telling to that row.

### A deleted panel category stopped every ticket of that panel.

`panel::open` and `public::ensure` used the saved category id as is, so after staff deleted it every create failed with a vague error. *Avoid:* as in "A saved id can point at something deleted": `tickets::channel_live` (cache, then Discord, only 10003 is gone) before using a panel category, else the ticket category through `ensure_category`, which `public::ensure` also calls.

### A deleted voice category got no Overview row

The create channel's picked category can be deleted in Discord. Each new channel then named it, Discord refused each one, and only the temporary voice log said so: the general "gone" row leaves voice picks to the voice rows, and those looked only at a full category. *Avoid:* a row that takes a setting over from the "gone" row reports each id of that setting. Test: `rows_name_a_gone_create_channel_and_a_full_category`.

### A drop-down role menu kept the id of a role made again.

A restore moved the saved menu, but not the posted message: its options hold role ids, so a pick gave nothing. *Avoid:* an id that a posted message holds moves only with an edit of it: `reaction_roles::redraw` queues that for each post that names a new id. Test: `a_relink_edits_a_posted_drop_down_menu`.

### A new Ticket category setting left every open DM ticket without relay and commands.

`ticket_here` took a DM row only when the channel sat in today's category, so a saved setting decided what an existing channel is. *Avoid:* the ticket's row decides; an in-memory set of open ticket channels keeps other messages free of a query (`may_be_ticket`). Test: `a_dm_ticket_stays_one_when_the_ticket_category_changes`.

### A role id saved in the config can point at a role deleted in Discord.

Auto Setup and Create Member role made a Member role only when the main-role list was empty. A deleted main role kept its dead id, so no Member role was made, the Overview "Main roles" check passed, "Move to main roles" stopped with "none of the main roles exist any more", and the same dead id as verification role gave members who passed the captcha no role.
*Avoid:* a check or "make it if missing" step tests that the saved role still exists in Discord, not only that the list is not empty. `checks` counts only live main and verification roles. `member_role_named` drops dead main and verification role ids before deciding; verification whose roles were all deleted gets the main role (verification with no role does nothing). Quarantine and staff roles already check this (`quarantine_missing`, `staff_roles` `alive`); EVERYONE_TO_MAIN skips dead main roles; channel gates (`channel_access::blocked`) count members without a live main role, so a dead id blocks them.

### A stored staff role deleted in Discord broke the channel fixes, and Fix All called it fixed.

The Overview row "Staff cannot use their channels" looked only at staff roles Discord still has, but its Fix and the Information part of "Channels without the standard permissions" wrote overwrites for every stored staff role (permit and level roles). A deleted one gave 404 and an "internal error" toast, and `info_access` stopped each Information channel at that write (staff go first), so members never got Information. That Fix answered ok with a `failed` count the page ignored, so Fix All counted it as fixed and the row stayed.
*Avoid:* every write of a stored role id checks it against Discord's role list first (`channel_access::alive`, `live_staff`, shared by the row and the fixes). A refused write says which channel and role and why (`channel_access::put`); an unexpected error names the issue, not "internal error" (`internal_text`, never the URL). A refused staff write in Information does not stop the member writes there (only a member or bot write does; @everyone's deny comes last). A fix that answers ok with `failed` or `catch_stays` shows as partly fixed (`refused` in the Overview page). The quarantine channel fix refuses with a plain reason when the stored quarantine role was deleted. `staff_access`, `information`, `info_access`, `verify_access` filter; the standard set and catch channel already stop when a main role is gone; Auto Setup's own staff roles are made in the same run.

### A ticket pinged and gave access to roles that no longer exist (`@unknown-role`).

Nothing removes a permit role row (`permit_roles`) when the Discord role is deleted or re-made, and the stored ids in `tickets.ping_roles` and a panel's `ping_roles` go stale the same way. `tickets::staff_roles` (channel overwrites, at creation and in the public-channel resync) and `panel::ping_staff_roles` (the staff ping of every ticket) read those rows as they were, so the intro showed two `@unknown-role` mentions and the overwrites carried dead ids. The dashboard's role picker lists only live roles, so a dead id stays in the saved value with no way to untick it (not changed: the picker's list can be stale, and dropping unlisted ids there could remove a valid new role; the bot skips dead ids instead). *Avoid:* every place that mentions or grants access to a stored role id first drops ids the server no longer has (`tickets::live_roles` / `live_ids`, which keep the list when the role lookup fails); the same for a new role mention anywhere else. The DB rows stay: `relink` re-points them when Auto Setup or the Overview Fix remakes a role. Checked: every `staff_roles`, `ping_staff_roles`, `ping_roles` and `<@&` in `tickets/`. Role pings in other modules read roles from config the dashboard validates at save, not from permit rows; not changed. Also: the ticket type is in the channel name (`name-type-number`, `tickets::kind_name`, set at creation for a panel type and in `workflow::set_kind` for every later change). Discord allows two renames per 10 minutes per channel: a refused or slow rename (5 s limit) is only logged and the type change stands. Nothing finds a ticket by its channel name (lookups use `channel_id`).

### The Fix for a level role moved fewer rows than a restore.

The dashboard's "Make it again" had its own short list, so feeds pinged the deleted role. *Avoid:* a row that holds a role id moves in `roles::move_in_rows`, which the bot and the dashboard share. Test: `a_new_staff_role_takes_the_place_of_the_old_in_every_list`.
