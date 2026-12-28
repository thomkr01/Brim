# An object was found by its name

When: Code looks for a role, channel or backup object that Brim made or saved.
Do: Match by the stored id first. A name match skips each live object that an id already matched, and is never a reason to delete. Names that must be unique are freed first.
Why: Two things can have the same name, and a name can change.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, restore and undo.

## Cases

### A backup restore merged two same-named roles or channels.

`backup::plan` matched image objects by id, else by name among live objects not yet used. With two "ticket" channels and one deleted, the deleted one name-matched the survivor before the survivor's id match ran, so nothing was recreated. *Avoid:* a name fallback skips every live object that some image object matches by id (`role_hits`, `chan_hits`). Test: `a_deleted_twin_is_recreated_not_merged_into_the_survivor`.

### Auto Setup deleted the server's own channels and roles that had a matching name.

`drop_named` deleted every text channel named like a log channel (`#mod-logs`, `#reports`, `#appeals`, ...) or `#verify-here` that the config did not use, and `quarantine_role` deleted every unused role named Quarantine, before it made a new one. The code cannot tell a leftover of an earlier Brim setup from a channel or role the server made itself, and anti-nuke ignores the bot's own deletes. *Avoid:* a setup never deletes a channel or role it did not make in this run. It takes over the oldest unused one with that name (`oldest_unused`). A log channel is moved into its category and its overwrites are replaced in full by the category's current ones (only adding denies left an old allow or Manage Permissions reading the logs). `#verify-here` gets the overwrites a new one would. Their messages stay. A Quarantine role must pass the same `unfit` check as a picked one (not @everyone, not managed, below the bot). No member may hold it (`ops::held_roles`; a held one would lock its members out with no quarantine row, case or release). It is stripped of its permissions. Other same-named ones are left alone.

### Discard in Edit in Discord made a second copy of a remade channel.

Discard and the Save list compared the saved layout with the server by id only, so a channel that an anti-nuke revert had made again counted as deleted. Layout Guard matched by id and then name. *Avoid:* everything that compares a saved image with the server first moves it to today's ids (`discord_edit::as_now`, the match of `brim_antinuke::plan`). Test `discord_edit::tests::save_and_discard_know_a_remade_channel_and_a_locked_one` (dashboard).

### Restore kept every channel named "server-locked" and put recreated channels at the bottom.

A nuker could name spam channels `server-locked` to keep them through a panic restore, and created channels got no position. *Avoid:* keep the notice channel by the id the lock saved (`Snapshot.locked_channel`), never by name. After the channel loop, one `update_guild_channel_positions` call puts created channels at their image positions, as roles already were.

### Restoring names that must be unique: A backup load could fail on category names that were swapped after the backup.

**A backup load could fail on category names that were swapped after the backup.** The load freed a clashing name by renaming it to "name (id)". That name could already exist (staff can type "B (5)"), and the unique check runs row by row, so the whole load stopped. *Avoid:* free every name first with a value the dashboard can never make (a leading space: names are trimmed), then set the names from the backup. Fixed in `crates/bot/src/msgbackup.rs`; test `swapped_category_names_still_load`.

### Voice off deleted the owner's own voice channels.

Voice cleanup deleted every channel in the Voice category with the create channel name. *Avoid:* cleanup deletes only `voice.made_channel` (or, for older setups, a "Join to create" channel in Brim's own category) and the category only when it is empty.
