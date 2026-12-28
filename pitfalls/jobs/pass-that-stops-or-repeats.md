# A walk or a one-time pass stopped early, or began again

When: A job or Fix walks servers, members, channels or rows, or runs once per server.
Do: Page until the page is short. Keep the place in the database (`scheduler::Walk`). Read first, then claim the once-row. A refused row moves to the end. Check the switch on each page.
Why: It was tried with one page and no failure.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A daily member list read kept its last time in memory, so every restart read every member again.

Sticky roles and the name logs read the whole member list of each server once a day. The time of the last read was in a map in memory: each restart read every member of every server again (100 requests per 100,000 members, for each feature), and a read that failed halfway waited a day and then began at member 1. `rr_strip` also began at member 1 after a failure. *Avoid:* keep the state of a repeated read in the database: `member_reads::due` (migration 4152) gives the read to do now, with the start and place of one that stopped; `page_done` after each page, `finish` at the end. A place older than a day is not used. A read that decides at the end (marks or deletes rows not listed) keeps its first start and judges rows by the time they were last written, not by a list held in memory. A walk inside a job uses `scheduler::Walk`.

### A member walk started again at member 1 after a failure, and never saw its switch turned off.

`raider_scan`, `verify_sweep` and `staff_role_off` page the members and act on each page: they use `scheduler::Walk` (`after` in the job's payload, saved with `done_to` after each page) and look at their setting again for each page. A new walk that acts per page does the same. `permit_sync` and `exempt_roles_move` need the whole member list before they decide anything (a cut list drops listed people or misplans the move), so they start again from the first page on purpose. `verify_catch_up` and `requarantine_missed` page the audit log, or re-queue themselves (`Deferred`), and are not resumed.

### A one-time pass at bot start must not repeat, and must not stop for good on a failed read.

The pass that shows staff roles separately runs at GuildCreate. On every start it would undo an owner who turned the grouping off; marked done before its reads, one failed read skips the server forever.
*Avoid:* read what the pass needs first, then claim the server's row (`INSERT ... ON CONFLICT DO NOTHING RETURNING`), then edit. A server with no staff roles yet is not claimed; the row is released when every edit was refused, so the next start retries.

### A refused write was counted for the whole loop, so later channels were skipped.

The Staff role removal skipped a channel when `failed > 0`, and `failed` counted all channels. After one refusal no later channel that staff see lost the role. *Avoid:* compare with the count from before this item. Test: `a_refused_write_keeps_the_staff_role_on_its_channel_only`.

### A role removal that Discord refused deleted the record of who held the role.

`rr_strip` read a refusal as "nothing to do": it deleted each `rr_given` row and the left-over mark, so the members kept the role and the Overview row was gone. *Avoid:* clean up only for a member or role that is gone. Keep the row of a refused member, go on with the others, and end the job with the error. Test: `a_refused_strip_keeps_the_members_it_could_not_touch`.

### A runner that looks at few plans per pass, and marks a plan late by the clock, loses runs under load.

A pass looked at 8 plans, one at a time, and a run was skipped when over an hour late, so many plans due in the same minute were skipped only because the runner was busy. *Avoid:* a pass takes 200 plans in 8 lanes, and a run is late only by the time Brim was down (runner start minus run time). 10,000 due plans start once in about 8 s.

### Auto backups reached only the first 200 servers.

`current_user_guilds` returns at most 200 rows, and a parse error read as "no servers". *Avoid:* `backup::all_guilds` pages with `after(last id)` until a page has fewer than 200 rows, and a failed page is logged. Any other job over every server must page the same way.

### Background sweeps stuck and kept state for good.

The message webhook sweep took 50 rows with no order, kept every row Discord refused (the same 50 came back each hour), and ran inside the scheduler tick. `MENTION_HITS` kept one entry per member who ever hit a scoped rule. *Avoid:* a sweep orders by age, moves a refused row forward (4xx; an outage is retried), and runs in its own task; a map keyed by member drops entries past the longest window (an hour for scopes) once it grows.
