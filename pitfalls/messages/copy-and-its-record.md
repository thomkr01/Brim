# A sent copy and its record moved apart

When: You post, edit, repost, delete or trim messages that Brim keeps a record of.
Do: Keep channel and message id at post time. A copy answers from its own stored body. A row with work left is not trimmed. A delete cleans every panel and post that points to it.
Why: Only the newest version, or only the database, was changed.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### A command with a file was deleted before the file was copied.

`ticketnote` deleted the staff message and posted a note with its text only, so an attached file, which only that message held, was lost. *Avoid:* copy the files first, and keep the message when one could only be linked and the member does not read the channel. Test: `a_file_on_a_ticket_note_is_kept`.

### A copy found gone kept the list's "Sent" mark

An edit of a copy that was deleted in Discord cleared only the row of the Sent log. The message still pointed at the copy, and no later step could clear the mark.
*Avoid:* every place that finds a copy gone calls `msgsend::copy_gone`, which ends both.
*Check:* `an_edit_of_a_gone_copy_ends_the_sent_mark` (crates/dashboard/src/embeds.rs).

### A copy had no message id while its pictures loaded

The send wrote `posted_id` after the reads that wait for pictures. A press in that time was refused, and a request that ended there left the copy with no id for good. *Avoid:* save the message id at once after the post, and the later facts in a second write. *Test:* `a_copy_has_its_message_id_while_its_pictures_load`.

### A deleted ticket panel message counted as posted

The body last sent was kept in memory, so the next save did not touch the message. *Avoid:* a delete event of a Brim post drops what memory says about it. *Test:* `the_public_channel_gets_its_button_back_and_keeps_a_locks_denies`.

### A DM copy that could not be looked up lost its row

The delete asked Discord for the member's DM channel again and read every error as "cannot be reached", so the row went and the DM stayed. *Avoid:* the row holds the DM channel; delete there and keep the row when that fails. *Test:* `a_dm_copy_is_deleted_in_the_channel_of_its_row`.

### A failed edit of a reaction roles post skipped the emoji clean-up

The new menus were stored, then a refused edit of the post ended the save before the picks of a changed emoji were forgotten and the reactions queued. The next save saw no change, and the catch-up took the roles. *Avoid:* `apply_change` in `reaction_roles.rs` does the steps that need only the row first, then edits the post. *Test:* `a_failed_edit_of_the_post_still_cleans_up_the_emoji`.

### A report post did not change when staff decided on the dashboard.

*Avoid:* store the post's channel and message id at post time and edit it from one bot job (`report_post`); appeal log edits go through one job (`appeal_log`) for the same reason.

### Deleting a form left its buttons on panels and review posts.

Saving the panel then failed on a missing form. *Avoid:* a delete takes the form out of every panel in the same transaction and queues `form_posts_gone` for its review posts; an old button answers "no longer in use".

### Old copies answered from the newest version.

Menus on a copy posted before the Sent log (`mb:<embed>:<row>`) were answered from `embeds.published`, which every new Send overwrites. *Avoid:* a posted copy answers from its own stored body: by its send id, else by its Discord message id, and the newest version only when neither is stored.

### The Sent log counted copies by slot with the wrong base.

`slot / 5` and `slot % 5` ignored the 5 fixed slots before the rows. *Avoid:* subtract the fixed slots before the row and column math.

### The Sent log trim dropped answers still waiting to be deleted.

Keeping the last 100 copies removed rows whose `delete_at` was still ahead, so "delete after" never deleted those answers. *Avoid:* a row with pending work (`delete_at`) is never trimmed; trim only finished rows.

### The webhook-deleted log gave one advice for every copy.

The "Message Builder Webhook Deleted" log said "send the message again, then delete the old copy in Discord" for all copies, but a sticky copy is replaced at its next repost and a trigger answer with a delete time is still deleted on time. *Avoid:* advice in a log or notice matches what happens to each kind of copy (kept, timed, sticky); check every source of `message_sends` when one text covers them all. A trigger answer whose timed delete failed was forgotten too: the claim clears `delete_at` first, so a failed delete writes a "delete it by hand" warning on its Sent log row. A sticky copy counts as sticky only while a sticky still holds it (`sticky_msgs.send_id`).
