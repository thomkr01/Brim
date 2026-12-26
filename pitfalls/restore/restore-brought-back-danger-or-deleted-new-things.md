# A restore gave back a danger, or removed what was made after the backup

When: A restore, revert or "make it again" writes state from a backup or a snapshot.
Do: Decide for each kind of thing: dangerous permissions and permit roles never come back alone, things the bot made later stay (`KEEP_FIELDS`), rows that live in the database stay. Name in the log what differs.
Why: An old image was treated as the right state in full.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: restore and undo.

## Cases

### A backup from before off gave the old Staff role its channel access back.

The role was no longer a level role, so nothing guarded it, and anyone with Manage Roles could hand that access out. *Avoid:* off, "Make it again" and a relink record the role and the time in `former_staff_roles`; every read of a backup image for a restore (`backup::latest`, `load`, `recreate`, the protected-channel copy) drops its overwrites from images taken before that time (`backup::Former`), while it is no level or permit role. Access given after off stays. A new read of backup images must go through `Former` too.

### A backup must not bring back a giveaway row.

Only the 90-day prune of ended giveaways deletes a row, and manual backups are kept for ever, so a load that restored rows would bring back a giveaway that already drew, and draw it again. *Avoid:* the rows stay in the database through a restore; only their channel and role ids move (`relink`). Panic and raids come back at start, but an open anti-nuke case is in memory only: the pause round also reads `nuke_incidents` before it resumes.

### A nuke revert moved every role to its backup place.

The role order call sent the image position of all roles, so a revert also moved roles that staff had sorted after the backup. *Avoid:* `backup::role_positions` with `made_only` sends only the roles that the revert made again. A full restore still sends every role.

### A refused detail failed the whole restore step.

A bitrate above the boost level made the channel step fail after the channel was already made, and the channel lost its position. *Avoid:* the details (`set_more`) run last, each as its own counted step, and only the allowed keys are sent.

### A remade log channel took old backup overwrites without saying so.

`copy_overwrites` uses the newest backup (a nuker may have added a grant first), which also undoes a later tightening. *Avoid:* the "Log Channel Deleted" alert names every role or member whose overwrite differs between the backup and the deleted channel (`protected::differing`).

### A restore deleted what setup had just made

Panic mode loads the newest backup and deletes the roles and channels that are not in it. The staff chats, #announcements, the categories and the Member role of a setup run were newer than the backup and on no list of things to keep. The 10 minute round could also save the server in the middle of a run and make that half server the newest backup.
*Avoid:* `sections::restore_keep` keeps what `setup_run::made` names (also of a run that goes on) and the main roles. `auto_job` takes no backup while `setup_run::going`.
*Check:* `a_setup_run_holds_the_backup_back_and_a_restore_keeps_what_it_made`, `a_restore_keeps_only_the_named_config_ids`.

### A restore dropped every member overwrite.

`map_overwrites` kept only targets in `id_map` (roles, channels, the guild), so a recreated or updated channel lost its member overwrites (ticket access, member mutes, Brim's own allow). *Avoid:* only role targets are remapped; a member overwrite keeps its user id. But an image can hold a grant a nuker gave himself, and a member overwrite beats the quarantine role's deny. So `execute` runs `guard_members`: a quarantined member's or a departed user's overwrite is dropped, an Update keeps a quarantined member's live overwrite (the quarantine deny), and every member who is not immune (or Brim) loses `DANGEROUS_PERMS` from the allow. `protected::copy_overwrites` drops member overwrites for the same reason.

### An anti-nuke revert of a role removal gave back every removed role.

`Inverse::AddRoles` gave even Administrator to a member quarantined since, and one deleted role stopped the rest. *Avoid:* the bot and the dashboard give back no role with dangerous permissions or a permit, and nothing to a quarantined member (left to staff, as the step text says). They try every role before they report the last error. The dashboard also reads the role lock snapshots, since a lock strips the bits that make a role dangerous.

### Panic's backup load deleted what the bot made after the backup.

A restore deletes every live role and channel missing from the image, protecting only the Quarantine role and log channels. Open ticket channels, a remade verification channel and Auto Setup's roles made after the last backup were deleted. *Avoid:* `sections::restore_keep` keeps a fixed list of config fields (`KEEP_FIELDS`: quarantine role, log channels, ticket category and log channel, anti-nuke's ticket categories, verification channel and roles), the permit roles and open tickets' channels; the bot's restore (panic, `/backup load`) and the dashboard's preview both use it. Do not keep every id in the config: most fields are Editor level, so an Editor could list a nuker's Administrator role in an automod list and panic would leave it. A keep or exempt list built from config names the fields it trusts.

### Restore could delete the catch channel, and an older image gave back dangerous overwrites.

`KEEP_FIELDS` lacked `catch.channel` and `catch.category`, so a restore before the next backup deleted the honeypot and its Information category. `newest_with` stripped `DANGEROUS_PERMS` from roles of an older image but not from channel overwrites. *Avoid:* every channel or role Auto Setup makes goes into `KEEP_FIELDS` and its test. A channel from an older image loses dangerous overwrite allows and counts in `stripped`, as a role does.
