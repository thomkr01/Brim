# A test judged the speed of the machine or the clock

When: A test measures time, frames, order or a queue.
Do: Hold the other side back with a flag, and judge an end state or a speed per second (`tests/e2e/motion.js`). Give a loaded pool a long `acquire_timeout`. Leave a full unit of margin to rounded times.
Why: A runner can be ten times slower.
Check: `tools/e2e-lint.mjs` for frame reads in browser tests; none for Rust tests.
Seen: CI and release, tests.

## Cases

### `one_mode_at_a_time_and_unsaved_work_blocks_a_new_one` failed about one run in three.

The test put its event at `started_at * 1000 + 1`, but `started_at` comes back as `extract(epoch ...)::bigint`, which rounds: a start in the first half of a second rounded down, so the event fell before the real start and was not noted. *Avoid:* a test time made from a rounded or truncated stored time keeps a full unit of margin (`(started_at + 1) * 1000`).

### A join test raced the runner's speed (2026-11-24)

`a_join_is_credited_and_a_raid_does_not_wait` failed on a busy CI runner. It asserted that a raid join returned in less than the tracker's batch time (window plus settle). The join itself took longer than that on the runner, although it never waited for the tracker. *Avoid:* a test that proves "A does not wait for B" holds B back (here the mock's invite list waits on a flag, `hang_invites`) and gives A a generous timeout. It never compares A's time with B's usual time.

### A load test queued more tasks than the pool could serve in 30 s (2026-11-24)

`forms::tests::ten_thousand_members_send_one_form` failed on a slow runner with "pool timed out while waiting for an open connection". The engine was not at fault: every send locks the form row (`FOR UPDATE`) so numbers have no gaps, and one send takes about 3 ms. The test starts all 10,000 sends at once on a pool of 10, so the last task waits about 30 s, the default `acquire_timeout`. A real member never waits that long (a Discord interaction ends after 3 s). *Avoid:* a test that queues many tasks on a small pool sets its own long `acquire_timeout`, so the speed of the runner cannot decide the result. Fixed in `crates/core/src/forms/tests.rs`.

### A motion check judged one frame.

`update_bar.js` failed a correct glide on the v2.0.3 tag: "the bar jumped 2.1 % in one frame". A slow runner draws fewer and longer frames, and one long frame of a glide moves the bar further. The same test also asked for 180 frames in 4 s, which only a fast runner draws. *Avoid:* follow a moving part only through `tests/e2e/motion.js`: judge the speed per second (`steps`, `pace`) or the end state with a tolerance (`waitForFunction` with a time limit), never the change in one frame or a frame count. The jump detector `jumps.js` measures a layout shift against the length of its frame and does not count a snap when the animation ended before the runner drew its next frame. *Check:* `tools/e2e-lint.mjs` fails a test that calls `requestAnimationFrame` outside `motion.js`, `settle.js` and `jumps.js`.

### A test measured how fast the machine was

`many_servers_heavy_jobs_run_together_and_before_waiting_form_answers` compared real time with a limit, to prove that the scans of several servers run together. On a busy machine the scans did run together, but took longer than the limit, and the test failed.

*Avoid:* a test proves what runs together, or what goes first, by the state and not by a clock. Let the stand-in for Discord keep the requests waiting (`Mock::hang`), then count who waits there (`Mock::hung`). A time limit in a test is only there to end a test that hangs.

*Check:* the same test, with no limit of its own.

### A test measured the machine and not the code

Four tests failed only when the machine was busy. Two gave a flood a number of seconds. One read a result after a fixed sleep and held a list back longer than the code waits for it. One opened its database connections inside a flood of 100 tasks: a new connection hashes the password in about 800 small steps, and each step waits behind all tasks, so it took longer than the 30 seconds the pool waits. The flood also ran in tasks whose panics nobody read, so the test showed a wrong count and not the error.

*Avoid:* count what the code does (calls, rows) and not seconds. Give the time to the code when it has a limit per minute (`msgmenu::pressed`). Wait for a sign that the work is done, with a limit far above every machine. Call `T::open_connections` before a flood, and unwrap each result of a `JoinSet`.

*Check:* run the test beside 24 busy loops on 4 cores.

### The 10,000-member forms load test failed now and then with "pool timed out while waiting for an open connection", and so could a real burst.

10,000 sends started at once queued on a pool of 10 connections. Every send locks the form's row (and the statistics trigger adds one more shared row), so the sends run one after the other at about 4 ms each: 10,000 take 35 to 40 seconds, longer than the pool's 30 second limit, and Discord wants an answer in 3 seconds anyway. A member at the end of the queue got "Something went wrong". *Avoid:* the limit is in the real send path: `forms::submit` lets 8 sends write at once and turns a send that gets no turn in 2 seconds away with `NotSent::Busy` ("Sorry, too many people are answering at once. Please try again in a moment."), storing nothing and keeping the member's answers (the bot shows Fix it). The bot also shows that message for any other pool timeout in a forms button. The load test goes through this path at full load: members turned away try again, and none gets a database error. A load test never gets its own limit that the real code lacks. The tests of one binary share those send slots, so any other test that calls `forms::submit` can be turned away while the load test runs: it sends through `submit_again`, which tries again, never through `submit` directly.

### The jump detector judged a frame on a slow runner as 1/60 s.

"route tabs: logging/brim/essential -> discord jumped" failed once in CI with a 15 px shift. The underline moves at most 8.3 px per frame of 1/60 s. `jumps.js` took the length of a frame from the ticks before the shift and treated a tick up to 8 ms before it as the same frame, but a slow runner times a shift up to 200 ms after its frame's tick (182 of 361 shifts measured more than 8 ms late), so a long frame counted as 16.7 ms. *Avoid:* a frame starts at its own tick and lasts at least until its shift is timed, and at least as long as the gap to the tick before. *Check:* `route tabs` and the switch row checks of `dashboard.js`.

### Two tests waited 30 seconds on a database that never answers.

`owner_gets_a_token_others_do_not` (MCP) and `icon_revert_clears_a_new_icon_and_refuses_a_bad_hash` (dashboard) use `connect_lazy("postgres://x@127.0.0.1:1/x")`. A path that reads the database waits for the sqlx default acquire timeout (30 s) before it fails. *Avoid:* a pool that must never connect gets `PgPoolOptions::new().acquire_timeout(200 ms)` (all four such pools: dashboard `main.rs`, `ops.rs`, `sections.rs`, MCP `tests/oauth.rs`).
