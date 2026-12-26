# The join path paid Discord calls per joiner

When: You add a lookup, a list read or a call to the path of a joining member.
Do: Read from the event and the cache. Read members in pages. Return at once when there is nothing to do. A raid pays once per batch.
Why: One call is nothing for one join and a rate limit for a raid.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### A normal join paid two Discord calls for Raider List evidence.

`join_raid` always calls `raiders::raid_flagged`, and `add_evidence` looked the server up (guild with counts, the bot's member) before it checked the list, also when nobody was flagged. Those calls ran before verification. *Avoid:* `add_evidence` returns at once for an empty list. A raid still pays them once per flagged batch.

### A startup catch-up read one member per row.

`requarantine_missed` did a member GET for each `quarantines` row at every GuildCreate, in the bucket that kicks and role edits share, and rows from members who left pile up. *Avoid:* read members in pages (`GET /guilds/{g}/members?limit=1000`, its own bucket), and put the check off while a raid or lock is on, in one `requarantine_missed` job per guild (`jobs::replace`; `enqueue` started a chain per GuildCreate) and for 30 minutes at most, then run anyway (a GuildCreate takes the first wait from the pending job, so a re-identify does not restart the 30 minutes; `lockdown::Deferred`). The job is in `jobs::HEAVY`: it pages members and would hold back unbans and raid retries in the serial light worker. A failed run queues the job too, and runs take a per-guild lock, so a restart's job next to GuildCreate never quarantines or logs one rejoin twice (the second run sees the first's action_log rows). Compare Discord's join time with a DB time only with a 30 s margin, since the two clocks differ. Later change: with 10 rows or fewer, and no more rows than member pages (count from `stat_members`), the check reads those members by ID instead (`BY_ID_MAX`), one at a time 250 ms apart, and only outside a raid or lock (the wait above). That is at most about 10 requests in 2.5 seconds, fewer than paging a server of 10,000 members or more, so it cannot crowd kicks or role edits. More rows page the list as before, so the rows that pile up keep this fix.
