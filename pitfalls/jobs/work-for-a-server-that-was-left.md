# Work went on for a server that Brim had left

When: A query or round goes over all servers, or you add a job kind.
Do: Leave out the ids in `guild_left`. Put a new job kind in `job_words::DROPPED_ON_RETURN` or `KEPT_ON_RETURN`.
Why: The rows of the server stay for some time.
Check: `tools/left-check.mjs` in CI job `check` fails on a query that forgets it.
Seen: jobs.

## Cases

### One held server Brim left failed the whole server list

The list asked Discord for the level on every server of a rescue claim. For a server Brim had left, that read is an error, so the person saw no server at all.
*Avoid:* a loop over servers from any table keeps only those Brim is in (`api::bot_in`) before it reads Discord.
*Check:* `a_held_server_brim_left_does_not_fail_the_server_list` (crates/dashboard/src/api.rs).

### The member total counted servers that Brim left

`stats::fold` left a server in `guild_left` out of `servers_total`, but not out of `members_total`, so the owner totals counted its members until the purge. *Avoid:* each query over all servers leaves `guild_left` out, also the second query of one function. *Test:* `members_are_counted`.

### Work went on for a server Brim had left

Brim was removed from a server, and its jobs, feeds, scheduled messages, ticket closes and unlocks still ran, failed at Discord and used up their tries. When Brim came back in the 30 days that its data is kept, an unban could be given up already, and an old lock or post could still come. Root cause: `guild_left` was read only by the data purge and a few rounds. The job claim and most queries over all servers did not know it.
*Avoid:* a query that goes over all servers leaves out the ids in `guild_left`; `jobs::claim_in` does it for every job. An outage sets no mark, so its jobs run as before. A new job kind goes into `job_words::DROPPED_ON_RETURN` (a lock, a punishment or a post that surprises people weeks later) or `KEPT_ON_RETURN` (without it somebody stays punished or locked out). Without a real return (`joined_at` before the mark) nothing is dropped.
*Check:* CI runs `tools/left-check.mjs`: a query that reads many servers leaves out `guild_left`, or stands in the list of the check with its reason. `the_words_are_everyday_words` (job_words.rs) fails on a kind with no choice, and a kind that the scheduler runs must have words (lifecycle_tests.rs). What happens: `no_round_works_for_a_left_server`, `a_return_drops_what_nobody_expects_any_more` (left_tests.rs) and `a_left_servers_jobs_wait` (jobs.rs).
