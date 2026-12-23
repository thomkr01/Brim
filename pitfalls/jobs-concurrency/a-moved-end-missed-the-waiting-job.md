# A new time did not reach a job that waited for its retry

`scheduled_jobs.waiting` was read by `enqueue_once` only. Every other query for "the pending job" still took a waiting retry for a running one: a new end time of a giveaway made a second end job, "End now" was answered with "it ends already", a timeout did not move the time limit to verify, and a stopped "give a role" run left its job.
*Avoid:* a query for the pending job says `(waiting OR locked_until IS NULL OR locked_until < now())`. One that moves the job also sets `locked_until = NULL, waiting = false, attempts = 0`, or the job still waits for the old retry time. Not so in `panic.rs` (`ends_later`, `resume`): an end of panic mode that waits for its retry has begun, so it is not pending there.
*Check:* `a_pause_holds_entries_and_the_draw_and_moves_the_end`, `a_waiting_retry_is_the_pending_job` (called by `claims_in_order_and_never_twice`).
