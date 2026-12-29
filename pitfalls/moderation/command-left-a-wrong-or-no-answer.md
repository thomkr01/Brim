# A command said it worked, or said nothing

When: You change how a command, a confirm button or a bulk action answers.
Do: Catch each error and an empty result. No valid target is a refusal. A bulk action says "X of Y". A second press gets an answer. A purge answers in its own note.
Why: Only the good way was answered.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation, tickets.

## Cases

### `backups` with a space after the prefix read the command word as the subcommand.

It read the raw message again and skipped one word, but `t! backups take` has the prefix as its own word. *Avoid:* take arguments from the text after the server prefix, not from the whole content. Test: `a_space_after_the_prefix_does_not_move_the_backup_arguments`.

### `closeall` said "all closed" when closes failed, and the metrics endpoint died on one error.

Failed closes were only logged, and `metrics::serve` returned on the first `accept` error (EMFILE). *Avoid:* a bulk action reports "closed X of Y" (`tickets::close_all`, after a Yes/No through `confirm`) and does not delete the channel that holds its own answer; an answer to a message that may be gone is best effort, never `?`; a long-lived listener logs an accept error and goes on, with a cap on parallel answers.

### `tshoot lockdown` that failed part way logged no change.

A refused role edit returned at once, before the log with the old permissions, and a second run skips the roles that comply. *Avoid:* stop the loop, send the log, then return the error. Test: `a_lockdown_check_that_fails_part_way_logs_its_changes`.

### A chain of empty private answers answered nothing.

The send check read the answer of an answer button only, not of the answer steps of a chain, so a button with empty steps was posted. A press skipped each step and sent an edit with no text, which Discord refuses. *Avoid:* a check of a button reads its steps too, and a joined answer with nothing in it says a short line. Tests: `an_empty_answer_step_is_not_ready`, `a_chain_joins_its_steps_and_stops_at_a_refusal`.

### A command with no valid target said it succeeded.

`t!warn @role` resolved no member and still replied "All members were warned!". *Avoid:* the shared target loop in `commands.rs` returns early with no targets and asks for a member when no name failed (a failed name was already answered). It is the one loop every mod command uses.

### A failed confirmed command left "Working on it..." on screen.

An error from `guild_info`, `cfg` or `Pending::run` returned through `?`, so nothing replaced that line. *Avoid:* `handle_confirm` catches every error of the run and an empty result and writes "The command did not finish: <reason>" in its place.

### A new DM button answered after its REST work.

The member's ticket type menu in the DM saved the type, posted, logged and updated staff buttons, and only then answered Discord, so a slow API showed "This interaction failed". *Avoid:* every new button handler defers first and edits the answer at the end, also when it copies a flow (`staff_button` kindset) that already does.

### A note that the ticket log refused got no answer

`ticketnote` in a panel ticket deletes the command first, and then posted the note with `?`. A refusing log channel lost the text with no word. *Avoid:* after a command is deleted, each failure gets an answer that says what was lost. *Test:* `a_note_that_the_log_refuses_is_answered`.

### A purge's result went to a message the purge deleted.

After a confirmed `t!purge` the result edited the question, which was among the newest messages and so deleted; the mod log had no channel, filter or skipped count. *Avoid:* a purge posts its own note in the channel (`modcmds::post_briefly`, removed after 10 s), sets `Applied::posted` so no reply repeats it, and its mod log entry adds Channel, Deleted, Not deleted (older than 14 days), Filter and time (`purge_log`). `t!purge N` and `/purge` count N messages from before the command (`ModCmd::Purge::before`: the command message or interaction id); the command message (`own`, real message ids only) goes in the batch, uncounted and best effort, and the question is deleted after the note. When the mod log and the Message Delete Bulk log share a channel, the bulk embed is held back and its file goes under the case (`purge::on_bulk`, one entry); a bulk delete is matched to its purge by message id, so two purges in one channel keep their own files, and a failed purge sends what it held. In different channels both stay. A refused purge says "I lack Manage Messages or Read Message History", not the role-order text of `http_err::why`.

### A second Yes press showed "This interaction failed".

`confirm::handle_confirm` acknowledged Yes with `DeferredUpdateMessage`, which changes nothing on screen, so during a slow run (`t!purge 100`) the question and its buttons stayed and the moderator pressed again. That press found the row taken, was treated as "expired" and tried to rewrite the question to "Timed out, nothing was done." while the first run was busy and the purge deleted that very message. *Avoid:* the first answer is an `UpdateMessage` that removes the buttons and shows what runs ("Purging messages..."); a press that finds no row gets an ephemeral reason from the command's snowflake age in milliseconds (`gone_text`: already answered, or timed out after 10 s) and never touches the message. A late press leaves the row, so the expiry job closes the question. One handler serves every caller (ban, kick, timeout, warn by id, hackban, unban, quarantine, purge, note sweep, closeall, slash and prefix).

### A warn whose auto action failed said nothing.

`apply_dm` dropped the error from `apply_warn_actions`, so the reply said the warn worked while the timeout or kick never happened. *Avoid:* log the error and add "Warn saved, but the auto action failed" to the reply.

### The default result embed of `verify` and `quarantine` dropped why the action was another one.

The embed shows the member and lines 2 and later of a reply, so "no role was added" and "the bot could not be quarantined" on line 1 were lost. The same commands then dropped the action itself ("Kicked", "Released from quarantine"). *Avoid:* every fact of another action stands from line 2 on. Tests: `verify_of_a_listed_member_keeps_the_list_off_them`, `a_bot_kicked_in_place_of_a_quarantine_is_named_in_the_result`.
