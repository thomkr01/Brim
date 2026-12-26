# A timed change never ended

When: A command makes something for a time.
Do: Queue the end job in every branch, and drop older ones.
Why: One branch returned before the job.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules, restore and undo.

## Cases

### A timed thread lock never ended.

`lock_marked` queued an `unlock` job for timed server locks but not thread locks, so `t!lock 1h` in a thread stayed locked. *Avoid:* the thread branch queues the same `unlock` job with its `lock` kind, and a thread lock or unlock first drops older timers of that thread (`forget_timers`), so an old timer cannot lift a newer lock. The dashboard's "unlock all" does not delete every `unlock` job: it does not lift threads, so their timers stay, and the bot drops the timer of each lock it lifts.

### Queue the undo before the action.

(#111)
A restart between a temp ban and its unban job made the ban permanent. Same for removing main roles on timeout and for timed locks.
*Avoid:* queue the undo job first, then act. A failed action leaves an undo that finds nothing and is dropped. Nuke reverts get a guard job that reruns after a crash.
