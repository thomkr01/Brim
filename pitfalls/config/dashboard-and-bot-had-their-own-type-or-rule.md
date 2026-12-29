# The dashboard checked a setting in another way than the bot reads it

When: You check, import or read a settings section on the dashboard.
Do: Use the type and the rule in `brim_core` that the bot uses. A save and an import run the same `section_ok`. A page lets a field show only what the server accepts.
Why: Two copies of one rule move apart.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A command for Brim's own records asked for the role order.

`clearwarns`, `clearstrikes` and the note commands were refused for a member ranked above Brim, while they change only the database and the dashboard allowed them. *Avoid:* the role order is checked only for an action that Discord would refuse. Test: `records_of_a_member_above_brim_can_be_changed`.

### A dismiss in Discord was not counted as one on the dashboard was.

The dashboard recorded a `report_dismiss` staff action and the button on the report log recorded nothing. *Avoid:* both ways into an action write the same record, only when the action took effect. Test: `a_dismiss_press_counts_for_the_moderator`.

### A moderator could write a note about another moderator on the dashboard, but not in chat.

The note commands went through `permits::check`, the rule for a ban or a timeout, which protects every permit holder. The dashboard had its own rule for a record.
*Avoid:* whether a person may change a case or a note is asked of `permits::record_refusal`, on both sides. `permits::check` is for an action on the member. Test: `a_note_follows_the_record_rule_and_not_the_permit_protection`.

### A picker's filter is not validation.

The UI left the quarantine and main roles out of the role picker, but the server took any role id, and the UI's own list still offered roles the server would refuse. *Avoid:* the server validates with the same rule (`Ctx::pickable`) and sends the allowed ids, and the UI offers only those.

### A queued job was refused by a rule the dashboard did not have.

`protect::why` does not count a lock on one channel, but the bot takes and loads no backup meanwhile. The page said "queued" and the job only logged the refusal. *Avoid:* before a job is queued, ask what the bot asks when it runs it (`recovery::channel_lock`). Test: `a_locked_channel_stops_a_backup_and_a_load`.

### An import wiped this server's own ids, and a rollback skipped the checks of a save.

`import_config` dropped every id of the file with no regard for this server (logs stopped, the quarantine role and permit roles and members went, permits the file lacked were deleted, a part switched on stayed off with its module). Rollback wrote the whole old version back with its own copy of the checks: no server-key keep, no value repair, no Tickets or Voice channel step or protection check, keys of removed sections came back, the permits and level roles came back on one click, and a data delete's "0" ids came back. *Avoid:* the file's ids are swapped for this server's own value (`own_ids`; where this server has none the id is dropped and named); a save, an import and a rollback all call `prepare_value` and `section_ok`, and `module_channels` and the module switch rule; a rollback takes only the sections picked, the permits only when picked, never a person back (`keep_current_members`), never a removed section, and drops "0" entries (`drop_erased`). A new write path for a config section calls the same steps, never its own copy.

### Settings import took ids and Brim-set keys that a save refuses.

Import cleared an id from the file only when it was 17-20 plain digits, but the bot's id parse (`u64`) also reads `"+<id>"` and `"000<id>"`. Import also skipped the save's checks that ask Discord (`check_ids`, `check_held_roles`, `users_only`, `commands_known`), and it took `voice.category` and `voice.made` from the file. A file with `made: true` and a real category of the server made the next Voice off delete that category. Root cause: import had its own copy of the save rules, and an id test that did not match how the bot reads ids. *Avoid:* `is_id` uses the bot's parse; a save and an import run the same `section_ok` and `keep_server_keys` (test `import_clears_ids_in_every_form_and_keeps_server_keys`). A new check of a section save goes into those, not into one route.

### The dashboard told a held member that the roles were on their way.

The bot takes `alt_ban_action` for a match with a banned member; the verify page looked at `alt_action` alone. *Avoid:* a page that tells what the bot will do reads every key the bot reads for it. Test: `a_ban_match_is_held_by_its_own_action`.

### The dashboard validated a section with a smaller type than the bot reads.

`verification` was checked as `VerifyCfg`, but the bot parses `VerificationCfg` (also `channel`, `roles`), so a bad role id was saved and the bot read the whole section as default (off). *Avoid:* a section type both sides parse lives in `brim_core::sections` and the dashboard validates with that exact type.

### The lock check took the golden channel for off while the Moderation module was off.

The check wrote its own rule for "the golden channel runs" and kept a Moderation test from an older version. The bot no longer stops the golden channel when Moderation is off, so the check reported the channel's own access as a way around a lock. *Avoid:* every place that asks whether a section runs uses `overview::on`, the one rule from its switch and `sections::module_of`; never a copy with module keys typed in. *Check:* the test `golden_channel_is_checked_against_its_layout` in `crates/dashboard/src/lockdown.rs` holds Moderation off and Protection off; `grep -n '\["modules"\]' crates/dashboard/src` shows each place that reads a module key by hand.

### The settings command saved what a dashboard save refuses.

The dashboard got two new checks (which roles Brim may give to members, and one channel for both verification and quarantine) and the settings command in Discord did not. A verified role with Ban Members was saved and then given to nobody. *Avoid:* a new refusal of a save is made for the command too: ask `give_role::allowed`, or put the rule in `brim_core` and call it in `save_with`. Test: `refuses_what_a_dashboard_save_refuses`.

### The timeout command stored an inverse that no revert could read.

It wrote `{"op":"untimeout"}` as JSON by hand, and `Inverse` had no such variant, so Revert failed with "unknown variant".
*Avoid:* every written op is a variant; test `every_written_inverse_is_known` reads the sources.

### Verification counted as on while its module was off

With Server Joins off, the Overview, the website forms and the verify page read the stored `verification.enabled` and acted as if verification ran, so members were refused as unverified with nothing to verify them. *Avoid:* ask `overview::on` whether a part runs. Test: `no_member_is_unverified_while_server_joins_is_off`, `verification_in_an_off_module_has_no_rows`.
