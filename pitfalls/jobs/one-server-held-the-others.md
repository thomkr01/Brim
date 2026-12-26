# One server or one long job held all others

When: You add a job kind, an event task, a loop over servers or a walk over members.
Do: Long walks run in `jobs::HEAVY`, protection in `jobs::PROTECT` or `jobs::URGENT`, side work in `jobs::LAST`. One job per server. A round does not wait for its slowest server. Cap the event tasks of one server.
Why: All work shared one line.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A few long walks held every heavy place

There are four places for heavy work. Four big servers that gave a role to everyone held them for as long as their walks took, hours on the biggest, and no other server's backup, giveaway end or Channel Setup push ran.
*Avoid:* a walk that saves its place ends its turn after two minutes when other work waits (`scheduler.rs::Walk::turn`, `jobs::others_wait`) and goes on a few seconds later from that place. It is not a failed try. A walk that keeps counts saves them with the place (`Walk::keep`, `Walk::count`).
*Check:* `a_long_walk_lets_others_go_first`.

### A flood of one heavy kind held back the important heavy jobs, and the Heavy round ran every server one after the other (2026-12-01).

The claim took heavy rows oldest first, and the Heavy round ran them one at a time. Thousands of due `form_response` rows (one per form answer) made a backup load, a giveaway end or a lockdown disconnect wait behind them. In the load test, with 300 older form answers and 8 servers each with a member scan, the first scan began after 12.1 s and all 8 ended after 19.4 s. *Avoid:* `claim_due` puts the `jobs::LAST` kinds (`form_response`, `form_roles`, `form_ticket`) after every other kind, and the claim returns the same order; `scheduler::heavy` runs the claimed jobs of different servers at the same time (4 at most, the pool has 10 connections) and one server's jobs in the claimed order. After the change: first scan 0.12 s, all 8 ended after 1.9 s. A new flood kind that is not time critical goes into `LAST`. A heavy job must not need that heavy jobs of other servers wait for it.

### A job that outlived its lease ran twice; a restart held its rows for the whole lease.

The lease (60 s, Heavy 15 minutes) was never renewed, and rows that waited behind a server's long job in its claimed list were only safe while the lease lasted. Fix: the process keeps the ids of the rows it holds (`jobs::HELD`, filled by the claim, emptied by `finish`, `retry`, `release`) and renews them every 20 s (`jobs::renew`, from the light worker's tick); the lease is 60 s for every lane, so a crashed process costs about a minute. At shutdown `jobs::give_back` (last step in `main`) frees them at once. `settle` stops a job after `job_max` (Light 15, Urgent 30, Heavy 60 minutes) and counts a failed try. A row deleted by someone else stays in `HELD` until the process ends; the renew of a missing row does nothing. A job needs its own limit above `job_max` if it must run longer. The limit counts the wait for a per-server lock too. `renew` holds a lock (`RENEWING`) while it reads the set and writes the leases, and `retry`, `release` and `give_back` take it before they leave the set: without it a renew that read the set just before a retry wrote the full lease over the retry time (the light retry test saw 65 s instead of 10 s).

### A lock waited for the jobs that were claimed before it

The light worker took protection jobs first, but only among the jobs of one claim. A server's jobs run one after the other, and its next claim comes when they are done. So a lock, a timed unlock or the end of panic mode waited for up to 50 slow jobs that were claimed a moment before it.

*Avoid:* the kinds in `jobs::PROTECT` have a worker of their own (`Lane::Protect`, `scheduler::run_protect`). An order within a claim does not help a job that comes after the claim. Raid punishments run beside each other on tasks of their own, so a lock does not wait for them.

*Check:* `protection_does_not_wait_for_the_servers_other_jobs` (job_line_tests.rs) and `protection_has_its_own_lane` (jobs.rs).

### A lockdown follow-up that talks to many members (2026-12-01)

The lockdown also disconnects everyone in Brim's temporary voice channels (`temp_voice::disconnect_all`). A review found these traps. *Avoid:* (1) A loop over members in the Light lane (60 second lease) is claimed twice and blocks unlocks: a job that loops over many members goes in `HEAVY`, and is queued with `enqueue_once`. (2) A call made seconds after the voice cache was read hits a member who has moved on: check again right before each call. (3) Check that the lock is still on before each step. (4) Repeat a call only for 429 and 5xx, never for 403 or "not connected". (5) A restart can run the job before voice states are known: `temp_voice::restart` runs it again. (6) A ping in a message that a server owner can edit (`voice.claim_open`, `@here`) is allowed only for that key, only while the channel is hidden (a shown channel is visible to the whole server), and at most once a minute per channel.

### A walk looked at protection and settings only between pages

One page is 1,000 members, and a give is one Discord call for each: minutes. Verification that was turned off, or a raid that began, was seen only at the next page. The lockdown's voice disconnect was a heavy job of the same server, so it waited for the whole walk.
*Avoid:* look every few seconds by the clock, not by the page (`LOOK_EVERY` in `verify.rs`), with the place saved. A part of a protection is on the `URGENT` lane, never on the lane of the walks.
*Check:* `the_pass_stops_inside_a_page`, `retries_start_in_seconds_and_grow` (the lane).

### A walk on the light lane held a server's protection jobs (2026-12-09, P11).

The reaction role catch-up and role strip page every reactor or member for minutes. They were light kinds, and the light lane runs one server's jobs one after the other, so a dashboard Lock, a timed unlock, the end of panic mode and a raid punishment of that server waited behind them after every restart. The catch-up also started again from the first menu after a failure, and urgent jobs gave up after 2, 10, 30 and 30 s of a Discord or database outage. *Avoid:* every job that pages members or reactions is in `jobs::HEAVY` (test `member_and_reaction_walks_run_on_the_heavy_lane`) and saves its place (`Walk`, `jobs::save_place`); `jobs::PROTECT` has a worker of its own, and the push pause reads the same list; an outage (`http_err::outage`) does not count as a try of an urgent job for 30 minutes, and a try that moved a walk's place does not count for a day (`jobs::retry_free`).

### Long work under a global lock.

(#100)
Similarity compared whole 4000-character messages (quadratic) while holding the global heat lock.
*Avoid:* bound the input (first 500 characters) and keep work under shared locks short.
The same holds for a claim: `voice_nuke` held the guild's fetch claim while counting, and counting can start a nuke run of tens of seconds, so no other voice update of the guild was fetched meanwhile. The claim covers only the fetch (`run` takes `fetch` and `apply`); the one-run-per-actor claim of the nuke run is separate and unchanged.

### One server's big job delayed another server's panic start.

`panic_start` and `nuke_revert` shared the one-job-at-a-time heavy worker with `backup_load` and `raider_scan`; a scan of a 30,000-member server held another server's panic start 3.25 s (minutes for bigger ones). *Avoid:* kinds that must start at once go in `jobs::URGENT`, with their own worker (`scheduler::run_urgent`, each job in its own task); any kind that can run for minutes goes in `HEAVY` (test: `a_big_job_in_one_server_does_not_delay_another_servers_panic_start`). A panic could then start in the middle of a backup load, whose later steps wrote the locked permissions back: a full load checks for a lock, panic or running nuke revert before every step (a revert and a load would recreate the same channels), and a stopped load writes no server settings or role order (`backup::halt`, test: `a_full_load_stops_when_panic_or_a_nuke_revert_starts`). Heat panic could do the same.

### One slow server held the automatic backup loop.

The 10 minute loop saved one server after another, so one slow server delayed every later server (8 servers, one 600 ms slower per call: nothing saved in 60 s). *Avoid:* the loop only queues one `auto_backup` job per server; the job line (heavy lane) runs a few at once and re-checks the config and `protecting::backup_ok` when it runs.

### The Heavy worker waited for its slowest server before it took new work (2026-12-01).

`scheduler::heavy` ran one batch of up to 50 jobs and waited for all servers in it. A 15 minute backup load in one server held every new heavy job of the other servers, and a server's next job could start beside its running one if it was claimed again. Load test: server B's scan, queued 1 s after A's 6 s scan began, started after 5.4 s; now 1.0 s (the worker's 2 s tick is the only wait). *Avoid:* the worker (`run_restore`) keeps a set of servers that have heavy jobs claimed and not done (`Busy`, freed by a drop guard, so also after a panic), claims with `jobs::claim_due_skipping` without those servers, and starts at most as many servers as there are free places out of 4 (`HEAVY_PARALLEL`; the pool has 10 connections) and gives the rows of the others back with `jobs::release` (a count of busy servers that included queued ones let 26 queued servers hold an important job; the reviewer found it). Eight servers with a scan each end after 1.9 s instead of 19.4 s: a server that ends its jobs wakes the worker at once (a `Notify` in `Free`), the 2 s tick is the fallback; the same 8 servers take 1.9 s, as before the busy set. Rows of a busy server stay unclaimed, so the same server never runs two heavy jobs at once and a row is never run twice (the lease is renewed while the process holds the row, `jobs::renew`; two bot processes on one database would not be safe). A heavy job that runs longer than an hour is stopped (`job_max`) and counts as a failed try. After a restart the set is empty; rows the old process gave back at shutdown are free at once, rows of a crashed one come back when their 60 s lease ends. Do not claim heavy rows anywhere else without `Busy`. A job that must run longer than an hour needs its own limit.
A server's own list is fixed once claimed: 49 waiting form answers claimed before a new backup load of the same server run first (the claim order puts the important kinds first only among the rows due at that claim).

### The light lane ran one job at a time for every server, and a flood of side tasks had no cap.

`round` ran each claimed light job in turn, so 500 raid punishments of one server held every other server's unbans and unlocks, and the hourly sweeps and `expire_cases` waited behind them. Fix: `server_round` (the heavy lane's code, with `Busy` per lane) runs up to 8 servers at once, one server in order. Side tasks (`SPAWNED`) start on a task of their own as soon as the round claims them (not in their server's order) and take a permit of `SIDE` (8) first; a task waits for its permit without a database connection and its lease is renewed meanwhile (it has its own `Forget` guard; the server's `Free` guard holds only the ordered rows, or it would stop the renewal of a side task that still runs). A side task that waits for a per-server lock holds its permit: do not add a kind that waits long for a lock without thinking of the cap.

### Unbounded event tasks took every database connection (2026-12-09, K4).

One task per gateway event and no cap: a wave of 2,000 joins queued 2,000 tasks on the 10 connections, and an urgent claim waited about 0.5 s (2.8 s at most) while the database answered in 1 ms. A bigger pool (20) did not help. *Avoid:* events of one server take one of 16 turns after the part that must run before any await (`events::turn`); audit entries and interactions take none. A wait for another event's state reads state noted before the turn (`note_parent` moved there), or a cap can make it wait on an event that has no turn yet.
