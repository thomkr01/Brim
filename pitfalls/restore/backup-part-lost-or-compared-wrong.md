# A backup lost a detail, or two equal states looked different

When: You add a part to a backup or a layout file, or compare a backup with the server.
Do: Keep the parts as Discord sends them. Map ids inside texts too. Read a missing part as null in both sides of the compare. Take the image that has the object, not always the newest.
Why: Save, load and compare knew different lists of parts.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: restore and undo.

## Cases

### A backup lost the webhook picture of its messages

The cleanup of uploaded pictures looked at the saved messages only, so it deleted the webhook picture that a stored backup still named, and a load brought the message back with a dead link. *Avoid:* a cleanup asks every place that can bring the item back. Pictures that only backups name have their own bound and no place in the upload limit. Test: `a_picture_of_a_backup_stays_and_takes_no_place`.

### A deleted object came back only from the newest backup.

`backup::recreate` read only `latest`, so a backup that missed the object (taken mid-nuke, or after a delete not logged in time) made it unrecoverable, and the auto backup could run during a nuke or panic and save the damage as the newest image.
*Avoid:* recreate each id from the newest image that has it (`backup::newest_with`), and skip the auto backup while a nuke run or panic mode is on (`backup::under_attack`). A role from an older image may predate staff removing a permission, so it comes back without `DANGEROUS_PERMS` and the anti-nuke report says how many.

### A forum tag or channel part with a null value showed as a difference.

Brim's backup read drops null parts, and Discord and a layout file send them (`"emoji_id": null`). `more_differs` saw a missing part and a null part as different, so a load said the forum channel still differed. *Avoid:* `tags_only` drops null parts of a tag, and `more_differs` reads a missing part as null. The test `emojis_stickers_and_sounds_load_with_the_new_ids` loads a forum with such tags against the mock server and reads the check.

### A layout file load said a channel still differed when its topic named a channel or role.

The check after the load compared the file's topic, with the file's ids, to the topic on the server, with the new ids. *Avoid:* the check compares against the file with its topics moved to the new ids (`layout_file::topic_mapped`). The test `a_file_from_one_server_loads_whole_onto_another` runs a whole load, Add and then Match, against a mock server that makes, changes and deletes roles and channels as Discord does (`test_support::Live`), and reads the check.

### A load removed the channel access of bot and booster roles.

The plan mapped only @everyone and the roles it makes, so a full load sent each channel without the overwrites of managed roles, Brim's too. A layout file lists none of them. *Avoid:* `plan` maps each managed role that the image lists to itself, and `unlisted_managed` keeps what a managed role that the image does not list has now. The tests `a_load_keeps_the_access_of_managed_roles` and `a_layout_load_keeps_the_channel_access_of_bot_roles`.

### A restore lost voice, slowmode, forum and role details.

The image saved only name, topic, NSFW and overwrites of a channel, and only the plain colour of a role. *Avoid:* `ChannelImg.more` and `RoleImg.more` keep the parts as Discord sends them. A part that an older backup did not save is left alone, so an old backup never changes it. A forum tag keeps its id only while the live channel still has it, so posts keep their tags.

### The backup view sorted channels by category id, not position.

`(parent or own id, kind, position)` put categories (and loose channels) in snowflake order, so the tree did not match Discord, and matching children by category name broke when two categories share a name. *Avoid:* sort by `(voice, position, id)` and group children by `parent_id` (sent as a string: snowflakes lose precision as JS numbers).

### The layout load named its undo backup by a number the Backups list does not show.

The report kept the row id of the backup, and the Backups list shows each backup by its code. *Avoid:* a text that points to a backup uses its code. The full load test checks that the report's backup code is in the list.
