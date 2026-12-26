# A case edit or undo did more than its button said

When: You change a case, or undo from a case, a report or an appeal.
Do: Ask the permit perm of the effect. Check that the case is still the current one (`cases::not_current`). An edit that can remove history writes its own row. An edit with no change writes nothing.
Why: The button was seen as an edit of a text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### A case's `active` flag was changed with a weaker permit than the effect it has.

`closecase`, `opencase` (and the dashboard and MCP case edit) set `cases.active` with only the `cases` perm, which `timeout`, `kick` and `ban` also imply. On a warn case that flag is the warn points (`cases::warn_points`), so a member without the `warn` perm could remove or restore a warn. Root cause: the flag was treated as bookkeeping, but one kind of case reads it as the punishment. *Avoid:* an action never needs less than the permit perm of its effect. `ModCmd::CaseSet` on a warn case also asks `actor.has("warn")`; the dashboard `case_edit` refuses a change of `active` on a warn case inside the update (`c.kind <> 'warn' or c.active = $5 or $6`), so check and write see the same row. The text of a warn case stays editable with `cases`. Also: "Left While Timed Out" in the user info reply read `expires_at` (only a warn case has it); it reads `created_at + duration_s` and no later `untimeout` case.

### An undo of an old case lifted a punishment the case did not make.

A ban row in the dashboard's revert list (and an undo button on an old mod log) unbans whoever is banned now, also when another moderator banned them again later. Root cause: the stored inverse names the member, not the punishment. *Avoid:* an undo that starts from a case asks `cases::not_current` first: its ban or timeout ran out, a later case banned, timed out, quarantined or released the member, or the quarantine row is newer than the case. `undo::press` refuses with that reason and lifts nothing. The dashboard revert leaves such a row under "Skipped" (as for a server renamed again), also when a later `action_log` row bans or unbans the member (anti-nuke's ban rows have no case). The typed `unban`, `untimeout` and `unquarantine` name a member and lift what the member has now, on purpose. A ban made by hand in Discord opens no case, so only the run-out check can catch it.

### Editing or deleting a case left no trace.

Anyone with Manage Cases could rewrite or close a case and a trusted admin could delete one, with no record of who did it, so a staff member could hide their own history. `case_delete` also answered OK for a case that did not exist. *Avoid:* a change that can erase moderation history writes an append-only row (`cases::record`, kind `case_edit`/`case_delete`) in the same transaction, and a delete of nothing answers 404. Other erasing routes already keep history (`note_edits`, `handled_by`/`decided_by`; Revert Center and purge are logged).

### Reopening or dismissing a report on the dashboard erased its action.

`report_status` set `action = null` and cleared `handled_by` with no trace. *Avoid:* an `actioned` report keeps its action and handler (the route refuses it). A dismiss or reopen writes a `mod_actions` row (`report_dismiss`, `report_reopen`).

### Saving a note without a change was stored as an edit.

`notes::edit` always wrote a `note_edits` row and both callers logged a Modify, so Save twice gave a "x → x" history line and a log. *Avoid:* an edit that changes nothing writes nothing (`old.text <> $3` in the SQL) and the callers skip the log when `old == text`.
