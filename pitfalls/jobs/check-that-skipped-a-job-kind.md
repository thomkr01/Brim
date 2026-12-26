# A check of queued jobs did not know all kinds

When: You add a job kind, or a check over all jobs that people queue.
Do: Search the dashboard and MCP for each place that queues. Set the checks and wake-ups of the new kind in the shared lists.
Why: The list was written once.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### New jobs waited for the worker's tick.

Light 5 s, Heavy and Protect 2 s, Urgent 1 s, also for a job the dashboard queued. Migration 4150 sends NOTIFY `jobs` (the kind) for a row that is due at insert; `scheduler::listen` wakes the lane's worker (`Lane::of`). The tick stays: jobs due later, a lost signal (the listener wakes all lanes after a reconnect), retries. A job queued with a past time is signalled; a job queued with a future time is not.

### Two dashboard-queued job kinds were left out of the run-time re-check.

**Two dashboard-queued job kinds were left out of the run-time re-check.** #312 re-checked the asker of lock, unlock, lock update, panic start and backup jobs, but not the early `panic_end` (moved to now with `ended_by`) or the Raider List decisions (`raider_check`, `raider_lift` at server 0, no asker). Root cause: the list came from jobs that carried `by`, not from every place the dashboard queues or moves a job. *Avoid:* when a check covers "jobs a person queues", grep the dashboard (and MCP) for every `jobs::enqueue`, `insert into scheduled_jobs` and `update scheduled_jobs`, and decide per kind. An early `panic_end` is re-checked as panic start (Owner, Extra Owner, Trusted Admin); a refused one must not delete panic's only end, so `panic::keep_timed_end` puts the job back at `ends_at` (where the dashboard moved it from) without the asker. `panic::end_payload` keeps `ends_at` with `ended_by`, and the put-back adds no second end on a retry. A Raider List decision carries `by` and fans out only while that person is the bot owner; a dropped one DMs the bot owner. Left as is: `appeal_accept` (`decide` checks permits at run time), the timed `unban`/`timeout_renew` of a mod action, the member's own `verify_*` jobs, `permit_sync`, `verify_sweep`, `note_log`, and `raider_notify` DMs (a security alert must never be dropped).
