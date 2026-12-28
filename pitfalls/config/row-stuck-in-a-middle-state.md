# A row stayed "running", "approved" or claimed for good

When: A status row waits for a job, a run or a person.
Do: Name what ends each status. When the job is dropped, set a state that a person can act on. Free stale claims on each path that reads them.
Why: Only the good end was written.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A data request whose job was dropped stayed "approved" for good.

`datareq::run_job` returned an error when the bot owner was unknown (the Discord application lookup at start failed), and any other failing try errored too. After the last attempt the scheduler dropped the job, the row stayed `approved` without a job, `/mydata` refused a new request ("already asked") and the dashboard answers only `pending` ones. *Avoid:* a status row that waits for one job goes back to a state a person can act on when that job is dropped: an unknown bot owner (it cannot become known in this run) reopens the request at once instead of retrying, and the scheduler's give-up branch calls `datareq::gave_up`, which puts an undone request back to `pending` (test: `datareq::tests::gave_up_reopens`). Checked and fine: `auto_slowmode`, `raider_lift` (logs for a by-hand fix), `appeal_accept` (the appeal stays open; a dropped job unblocks a new accept); the Raider List decisions change no row that the job must finish.

### A Raider List appeal stayed open after its entry was removed

Remove and the scam expiry did not end it, and Deny then told the user that the appeal was denied. *Avoid:* every way off the list calls `raiders::close_appeals`. *Test:* `expiry_and_removal_lift_only_what_the_list_did`, `review_report_and_appeal`.

### A slot freed only by the next write locked the page.

A profile change holds a `reserved` row so one runs at a time; a row left by a restart (an Update restarts the dashboard) was freed only when the next change came in, but the page greyed its buttons while any row was reserved, so none could. *Avoid:* free stale claims on every path that reads them (`profile::sweep` in both the page load and the write), and finish a claim with `where status = 'reserved'` so a late answer cannot overwrite what the sweep wrote.

### A warning stayed after the fault was fixed

A refused edit of a giveaway message saved the "Brim cannot post" issue. Only a new post cleared it, so the card kept the warning after staff gave the permission.
*Avoid:* the good answer of the same call clears the issue that the refusal set, and only that one.
*Check:* `a_reaction_taken_away_and_a_good_refresh_update_the_message` (crates/bot/src/giveaways.rs).

### An MCP change stuck in `running` kept its body.

A restart between the claim and the final update left the row `running` with its body, and expired bodies were cleared only on the next MCP call. *Avoid:* `mcp::service` and the bot's hourly prune (`data_purge::purge_left`) close `running` rows older than 15 minutes and expire pending ones, both with `body = null`.
