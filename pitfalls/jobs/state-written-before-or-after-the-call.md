# The database and Discord disagreed after a failure

When: A step changes Discord and also writes a row.
Do: Write the intent first, act, then write the result. On a retry, look for your own earlier result. Undo the record when the act fails. Queue follow-up jobs in the same transaction as the result.
Why: A crash between the two steps left only one of them.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs, Message Builder.

## Cases

### "It is gone, so an earlier try of mine removed it" needs proof.

The lift took a missing ban to mean an earlier try had unbanned, and wrote an unban case in the bot's name even when staff had unbanned by a path the list never saw.
*Avoid:* record the intent (`raider_actions.unbanning = true`) just before the Discord call; only a retry that finds that mark writes the missed case.

### A done marker written before the action.

The NSFW scan row was saved as a hit before automod acted. A failed action left the row, and the unique key then made every later pass (preview update, edit, sweep) skip the message for good. *Avoid:* a marker that makes later passes skip work stands only once the work succeeded. Mark the errors that come after the punishment landed (`automod::Punished`; a saved strike counts as landed) and free it on every other error, so a brief DB error before the punishment is retried, while a failed case, log, lockdown or strike timeout after it never punishes twice. Free the whole unit a pass checks: the sweep skips a message with any row, so every row of the message goes, and its attachment ids are forgotten.

### A record written after a later call

A "One" reaction menu gave the new role and wrote the pick only after it took the old one. A failed second call left a role with no pick, so taking the reaction back did nothing.
*Avoid:* record each role right after its own call.
*Check:* `a_new_pick_is_kept_when_taking_the_old_role_fails` (crates/bot/src/reaction_roles/tests.rs).

### A retried job counted its own attempt again.

The verification deadline counted a time out before the kick or ban ran. When the removal failed, the job ran again and counted again, so one real time out could reach the 3 that bans, and each failed ban left an unban job behind. A wave of joiners that never verify could also fill the invite cap with retry invites.
*Avoid:* count an attempt only after the action it counts has worked; remove a job queued for an action that then fails; cap anything a joiner can make the bot create (retry invites: 20 per server per hour, none during a raid or lock, none with verification off). Keep such counts in the database (`verify_timeouts`), not in memory: the bot restarts several times a day. A delayed job about a member must check the member is still in the same stay: the verification deadline skips a member who joined less than the time limit ago (a quick rejoin). A timed unban must lift only its own ban: the verification time-out unban checks the ban reason first, so a ban staff put on top stays.

### A retry of a claimed run was refused by its own claim.

A "once" schedule that waited out a pause was claimed with `last_clock = now()`. The retry a minute later read that as "less than 15 minutes after the last run" and dropped the run. *Avoid:* a limit between two runs does not apply to the retry of one run (`waiting_once`). *Check:* `a_waiting_once_run_is_sent_after_a_short_pause`.

### A row was taken before a read that can fail

The held join question roles were deleted from the table and then judged with reads at Discord. A failed read lost them. *Avoid:* read before the claim, or write the row back on each error after it. *Test:* `held_join_question_roles_stay_when_the_role_check_fails`.

### A saved draw was never announced after a crash.

The end job saved the winners, then posted them and queued the DMs. A restart between the two left winners nobody was told about, and the retry saw the draw as done. *Avoid:* the save of a result queues its follow-up jobs (announcement, one DM per winner) in the same transaction (`giveaways::save_draw`). A DM job checks that the member is still a winner, and DM jobs run spawned (`scheduler::SPAWNED`), so 100 DMs do not hold back unbans. A cancel drops the end job only when it changed the row, so it never takes the retry from a running draw.

### A saved flag in memory was set before the commit.

Auto Setup set `saved` on its progress and then wrote the row. A database error at that write rolled the settings back, but the flag stayed, so the end of the run did not save them again. *Avoid:* write a clone with the flag and take it over only after `commit`. Test: `a_refused_progress_write_does_not_count_as_saved`.

### A schedule's claim moved `next_at` before the send, so an error after it lost a one-time schedule silently.

*Avoid:* an unread saver level after the claim sets the rule's `issue` with the reason. Nothing is paused.

### Never mark a row done before the Discord call.

The first Ban Sync copy set its row to `banned` before the ban; a crash in between left "banned" with no ban and the retry stopped. The claim that makes a step run once was used as the record that it happened.
*Avoid:* keep the row `pending` while the call runs. On retry, recognise your own earlier result in Discord (a ban whose reason starts with `Ban Sync from`), then move the row on with `UPDATE … WHERE state = 'pending' RETURNING`; write the case only if the row has none. Mark a row skipped only for a refusal, never while the action exists. The Ban here button does the same and gives the row back to `alerted` when the ban does not happen. Same pattern: `reports::report` deletes its row when the log message fails, `joingate::punish` records after the action, lockdown `locking` → `locked`, quarantine row written after the role change.

### One unreachable copy blocked the delete.

Delete removed up to 101 Discord copies inside an open transaction and stopped at the first 403, so earlier copies were gone, the message stayed, and every retry failed the same way. *Avoid:* commit the database change first, then remove the Discord side best effort and say what was left.

### Post first, record second.

A restart between the two posted a feed item twice or left a sticky copy nobody owned. *Avoid:* record first and undo the record when the post fails; a repost cleans copies that the Sent log has but no sticky points to.

### Write state after the Discord call, or roll it back.

The quarantine row was written before the role change. When the change failed, the bot believed a member was quarantined and refused a correct save later.
*Avoid:* write the row after the call succeeds, or delete the row you created when the call fails.
