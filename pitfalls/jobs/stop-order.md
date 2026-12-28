# Loops and jobs went on while the bot stopped

When: You add a background task, or change the stop.
Do: Start it with `stop::spawn`, or `events::spawn_waited` for work that must end. The pool closes last, after `give_back`.
Why: A task that nobody waits for still uses the pool.
Check: `tasks_start_under_the_stop` fails on a plain `tokio::spawn` in any bot source file.
Seen: jobs.

## Cases

### The background loops ran on after the pool closed.

At shutdown the bot closed the database pool while the message runner, the scheduler, its jobs and the feed loop still ran. Each one failed on the closed pool and logged a warning once a second: about 50 lines in 8 seconds. Some loops had their own `is_closed` check, the others not. A plain cancel is not enough either: the feed loop marks an event done before it posts it, and the log and audit loops take a batch before they send it. *Avoid:* a task that can outlive its caller starts with `stop::spawn`; a loop that takes work and sends it on starts with `stop::spawn_loop` and waits only through `Pause::wait`, so it ends its round first (`crates/bot/src/stop.rs`). `main` calls `stop::end_all` after the job give-back and before `events::shutdown` and `pool.close`. No loop checks the pool itself. *Check:* `stop::tests::every_task_ends_and_a_loop_finishes_its_round`; `tasks_start_under_the_stop` fails on a plain `tokio::spawn`.

### The bulk delete queue was cut at a restart

The delete worker started with `stop::spawn`, so a restart dropped the messages that waited in memory for the next call. *Avoid:* a worker that empties a queue held only in memory, and that ends by itself, starts with `events::spawn_waited`.

### The pool closed before the claimed jobs went back.

`events::shutdown` closed the database pool, then `main` called `jobs::give_back`, which failed on the closed pool ("giving the claimed jobs back failed"). The job signal loop (`scheduler::listen`) also warned each time its listener failed on the closed pool. The held rows stayed leased until the 60 s lease ended, and their try count stayed up. *Avoid:* close the pool as the very last step, after `give_back`. A loop that retries on a database error stops when `pool.is_closed()`, as the config and presence listeners do.

### The voice raid log ran in a task that nobody waited for

It moved from the event task to a plain `tokio::spawn`, and the check read three files only. A restart lost the log and the owner alert. *Avoid:* `stop::spawn` only keeps a task off the closed pool; work that must end goes to `events::spawn_waited`. *Test:* `tasks_start_under_the_stop`.
