# A giveaway step did not hold for many members or plans

When: You change a giveaway's entry, draw or repeat.
Do: One small indexed write per press. The plan's claim and the new giveaway go in one transaction.
Why: It was tried with a few entries.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A per-member path must hold for 100,000 members.

A giveaway can get 100,000 entries, and a button press can come from 10,000 members in a minute. *Avoid:* a press is one small indexed write (unique on giveaway + user, so a double press is a no-op) and a private answer, never a message edit; the shown count is refreshed by a job at most once a minute (`giveaways::queue_refresh` also skips the database for 60 s per server). Never load all rows to pick from them: the database draws (`ORDER BY -ln(1 - random()) / weight LIMIT n`, a weighted sample without repeats), and only the picked candidates are checked with Discord, with a cap on the checks. A change of rules does not re-check every entry; the draw re-checks the winners. Every query on a per-press path needs an index on its `WHERE` (migration 4061 adds `raid_log (guild_id, user_id)`). The load test `a_giveaway_with_100000_entries` measures it.

### A repeat that starts a giveaway must claim its run and make the giveaway in one transaction.

The message schedule stores the next run first and sends after, so a crash between the two loses a run. *Avoid:* for a plan, the plan row lock (`FOR UPDATE SKIP LOCKED`), the new giveaway (`giveaways::create_in`, under the per-server lock that counts the limit) and the next run are one transaction: two runners, a restart or a late tick start it once, and a crash starts it never or once, not twice. A run more than an hour late is skipped with the reason on the plan (the last run of a plan has 6 hours); a plan over the limit of running giveaways skips the run, it does not queue. "Start after the last giveaway ends" keeps `held` and looks again every minute: one indexed read per waiting plan.

### A timeout took the entry of a member

Brim takes the main roles of a member in timeout. The update without the roles looked like a lost role, so an entry that needs one was removed for good.

*Avoid:* a role that Brim holds back counts as held (`timeout_roles::with_held`).

*Check:* `a_timeout_that_takes_the_main_roles_keeps_the_entry`.
