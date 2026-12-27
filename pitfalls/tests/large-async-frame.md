# A large async function overflowed the stack

When: You add an arm to a large `match` in an async function, or await a whole command.
Do: Put it in its own function and call it with `Box::pin(..).await`.
Why: Each arm adds to one frame.
Check: `.cargo/config.toml` gives tests 8 MiB, so tests do not stop on it; none for the frame of the running bot.
Seen: tests.

## Cases

### A DB test overflowed the 2 MB test thread stack.

`verify_lifts_only_a_join_quarantine_and_admin_roles_need_staff` awaited `modcmds::run` many times inline. In a debug build its async frames took about 1.7 MB, and a small growth in the called code tipped it over; this aborts the whole test binary. It is not a recursion, and not the live bot (spawned tasks keep futures on the heap). *Avoid:* a test that awaits a big command future (`modcmds::run`, `on_audit`) in a helper or loop boxes it: `Box::pin(..).await`. Check with `RUST_MIN_STACK=1048576` when a test grows.

### A handler that awaited a whole mod command overflowed the test stack.

`undo::handle` awaited `modcmds::run` inline; that future is large, a test thread has 2 MB, and the test died with "stack overflow" instead of a failed assert. The mock also answered 404 to every interaction reply, so a handler that returns its error stopped before it acted. *Avoid:* a handler in the interaction chain boxes a large command future (`Box::pin(modcmds::run(..))`), which also keeps the gateway event future small. The mock in `test_support` takes interaction answers, follow-ups and edits.

### A test overflowed its stack on one machine and passed on another.

`quarantine_tests::the_rejoin_grace_covers_plain_roles_only` needs between 2 and 3 MiB of stack in a debug build: the audit and join handlers run deep call frames under one test. Test threads get 2 MiB, so the test passed in CI and failed with "stack overflow" on a work machine. Its futures are small (on_audit 20 KB, on_join 38 KB), so a `Box::pin` does not help. *Avoid:* `.cargo/config.toml` sets `RUST_MIN_STACK` to 8 MiB for every `cargo test`, on every machine. *Check:* the test runs in `cargo test --workspace` with no variable set by hand.

### A test with many calls of one large async function overflowed the stack.

`modcmds::run` holds every command's state in one future; two new arms made its debug frame large enough that an old test overflowed, and a new test with 11 call sites held 11 copies. *Avoid:* a new arm of a large `match` in an async fn goes into its own async fn called with `Box::pin`; a test that calls such a function many times calls it through one closure that returns `Box::pin(async move { .. })`. The scheduler's `dispatch` is such a function: a new job arm there calls its handler with `Box::pin`. CI's newer Rust showed it: the forms job arms made `a_raid_ban_discord_did_not_answer_is_retried` overflow the 2 MB stack, and boxing them plus the test's `on_join` and `dispatch` calls gave back the margin (it passes down to about 1.93 MB).

### A wrapper around a large future doubled the frame

`pace::hand_back` and `pace::once` take a future and hold it. In a debug build each layer has its own copy, so a few layers around the log path made the event handler need more than 12 MiB, and `work_that_staff_did_by_hand_leaves_the_overview` overflowed.
*Avoid:* a wrapper gets a boxed future (`http_err::short_waits` boxes by itself), and a path that many handlers use is boxed at its entry (`events::send_with`).
*Check:* the tests that call `events::handle` directly pass with `RUST_MIN_STACK=6291456`.

### The job dispatch had a 1.4 MB frame, and the check failed by chance with "tokio-rt-worker has overflowed its stack".

`scheduler::dispatch` is one async function with a match of about 65 job kinds. In a debug build the poll frame of an async function holds the locals of every arm at once, so a worker thread that ran any job used about 1.4 MB of its 2 MB (the heavy-lane load tests, which run several workers at once, fell over on some CI runs, on main and on unrelated branches). Found with gdb: run the test binary with `RUST_MIN_STACK` small, `handle SIGSEGV stop`, and print the stack pointer difference of each frame; one frame named `dispatch::{async_fn#0}` was 1.37 MB. *Avoid:* the match is split in four functions (`dispatch_a` to `dispatch_d`), each called as `Box::pin(..).await`, so only one group's frame is on the stack; `settle` also boxes `dispatch` inside the timeout. Smallest stack that passes (KB, `RUST_MIN_STACK`): `a_big_job_in_one_server_does_not_delay_another_servers_panic_start` 2187 before, 1150 after; `a_long_heavy_job_in_one_server_does_not_hold_another_servers_heavy_job` 1956 before, 913 after; `many_servers_heavy_jobs_run_together_and_before_waiting_form_answers` 1976 before, 935 after. A new job kind goes into the last group, not into a bigger one; when a worker test overflows, measure this way before changing anything else.
