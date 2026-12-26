# A claim, count or lock stayed after a failure

When: You take a claim, a counter, a place in a line or a lock in memory.
Do: Free it in a `Drop` guard that you make right after the claim. A claim row with no job may be taken over.
Why: Only the normal way out freed it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A claim freed only on the normal return stayed taken after a panic.

`voice_nuke` set `running = true` and cleared it only when the fetch loop returned, so a panic in a fetch left the guild claimed for good. `nuke_runs` had the same hole: a panicking run kept the actor claimed, so later events only logged rows and the guard job skipped the "running" run. A guard alone kept a second bug: `rerun` frees the claim when nothing new came in, then the run awaits `jobs::finish`, and its final remove could delete a claim a newer run took meanwhile (a third run next to the second). *Avoid:* free an in-memory claim in a `Drop` guard (`voice_nuke::Claim`, `antinuke::RunClaim`) taken right after the claim succeeds, and when anything else can free the claim first, let the guard remove only its own (per-claim token, `antinuke::release`).

### A claim row without its job blocked the channel for good.

An `auto_slowmode` row is claimed with `ON CONFLICT DO NOTHING`. When its `slowmode_off` job gave up after its retries (Discord down, a missing permission retried to the last attempt), the row stayed and every later start found "already owned". Also: a failed start deleted row and job even when the PATCH might have landed, the not-calm re-queue made a job for a row staff had removed, and a 403 was retried until the job gave up.
*Avoid:* a claim takes over a row with no pending job (`DELETE … WHERE NOT EXISTS (job)` in the claim's transaction, so a parallel claim conflicts instead of doubling it). Treat 50001/50013 as final (`http_err::forbidden_any`): end the claim and log it. Re-queue only while the row exists, under `FOR UPDATE`. Scope a job's rows to its own guild (`AND guild_id = $2`). A start that stops early because the channel already shows the auto value also gives a stuck row a new off job (`requeue_stuck`), since the claim's takeover never runs then.

### A heartbeat would outlive a run that panics

The heartbeat of a setup is a task of its own, ended by a line after the run. A panic never comes to that line, and dropping a `JoinHandle` does not end its task. The row would stay fresh, and block every Fix and every new setup until a restart.

*Avoid:* a helper task that says "this still runs" is held by a guard that aborts it on drop (`auto_setup::Beat`).

*Check:* the test `the_heartbeat_ends_with_a_run_that_panics` (crates/dashboard/src/auto_setup/runs.rs).

### A log channel stayed busy for good, and "queue once" counted a running job as queued.

`events::post_gathered` hands a channel's turn to the next waiting log. A waiter that was cancelled after its turn was sent but before it posted dropped the turn, and the channel was marked busy for ever. Five hand-written copies of "queue one job unless one waits" (`keyword_rule_sync`, `owner_check` in the bot and in two dashboard files, `raider_scan`) looked only at row existence, so a change during a running job was not synced. *Avoid:* a waiter owns a guard from the start that passes the turn on when it is dropped (`hand_on`). Every "queue once" is `jobs::enqueue_once`, which ignores a row whose lease is running. Found in the same sweep: `welcome.rs` held audit catch-up and data purge; they live in `audit_catchup.rs` and `data_purge.rs`.

### A panicking event handler left the in-flight count up.

`events.rs` decremented `IN_FLIGHT` at the end of the handler, so a panic skipped it and shutdown waited forever. *Avoid:* a drop guard decrements it on every exit.
