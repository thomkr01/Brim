# Two tests used the same id, rows or lock

When: You write a database or mock test that needs a server, user or message id, or a job.
Do: Take a base that no other test uses (search first). A test that ticks, sweeps or claims for the whole table takes the shared lock. Name the row that you read by a unique key.
Why: All tests share one database and run at the same time.
Check: `api::g3_handler_tests::every_test_server_has_its_own_base` (dashboard tests); none for the bot's `T::new` numbers.
Seen: tests.

## Cases

### `jobs::tests::claims_in_order_and_never_twice` failed by chance in CI: expected ["backup_load"], got [] (2026-11-30, fixed 2026-12-01)

`claim_due` has no server filter. It takes the oldest due rows of every server first, up to its limit (the test asked for 1000), and only then does the caller see them. The forms load test queues one due `form_response` row for each of its 10,000 sends. Once more than 1000 of them are older than the claim test's rows (which were set 5 seconds in the past), the claim returns none of the test's rows. It was not a second claimer. Shown by putting 1500 older due rows in the table: the same panic every time. *Avoid:* a test that calls `claim_due` enqueues at a run time older than any other test's rows (`oldest` in `jobs.rs`) and claims with a limit equal to its own row count, so it gets only its own rows and leases none of another test's. A limit of 1000 and a run time of "a few seconds ago" is not safe next to a test that queues thousands of due rows. Other crates do not claim in tests, except the bot's load tests, which run the scheduler in their own test binary.

### A data request test failed now and then: it read one of two rows by chance.

`datareq::tests::one_open_request_of_each_kind` makes a delete job and a show job for one user, then read "the" job with `fetch_one` on the user alone, with no kind filter and no `ORDER BY`. Postgres returns either row, so the test passed or failed by chance (it stopped an image build). *Avoid:* a test that reads one row must name that row by a unique key (id, kind with its unique index) or sort with `ORDER BY`. `fetch_one` takes the first row of many and never fails on two. The other reads of the data request, data page and alt finder tests were checked: each names a unique row.

### A global cleanup in one test deleted another test's rows halfway through its setup.

`raiders::expire` deletes every old rejected or pending entry in the database. Test 55 created old entries first and their evidence after, so test 54's parallel `expire` could delete an entry before its evidence existed (count 2 instead of 1). *Avoid:* in a test that calls a job working on the whole table, create the rows such a parallel run could act on last, so every state it can see is complete.

### A load test of the plan runner shared the database with other runners: `many_due_plans_all_start_once` failed with 0 or a few started plans.

**`many_due_plans_all_start_once` failed with 0 or a few started plans.** Two causes outside the plan code. (1) The test asked `due` for the oldest 200 plans of all servers and then kept its own; plans left by another test run filled the 200, so a lane saw none and stopped. (2) A dashboard server on the same database took the due plans with its own runner and moved them a minute on ("Brim could not run this plan"), because it cannot reach Discord. *Avoid:* a test of a runner picks its plans in the query, by its own server range, never by filtering after a limit. Never run a dashboard server on the database the tests use: give the server its own database (`createdb`), and start it only with that one.

### A load test over many server ids purged the rows of other tests.

The stats load test first took 2,001 ids at `5_404_000_000 + pid * 10_000`, and the other DB tests use `5 to 9 billion + pid`. Its `purge_guild` of each id deleted the jobs and forms of tests that ran at the same time, so those failed now and then. *Avoid:* a test that needs a range of ids takes it far from the others (the stats test uses 20 billion and up), and a single id stays `base + pid`.

### A READY test made the name log test skip its own server

`profile_log::tests::a_change_is_logged_against_the_last_seen_values` failed once in a local run: the daily member read count was not 1. `welcome::on_ready` marks every configured server that READY leaves out as left, and in the shared test database that is every other test's server too. `profile_log::sweep` and `sticky::sweep` skip servers marked left, so a READY test that ran at the same moment made the sweep skip the test's server. Only the READY tests took the `GUILD_LEFT` lock. *Avoid:* a test that calls `on_ready`, or a sweep or purge that reads `guild_left`, takes `test_support::GUILD_LEFT` first (the READY tests in `load_tests.rs`, the name log test, the daily member read test in `resume_tests.rs`).

### A schedule test failed about one run in six: another test's tick claimed its rule.

`msgrun::schedule::tick` takes the oldest due rule in the whole database. Two tests tick with a due rule at the same time, so one test's `tick` could claim the other's rule and send it through its own mock, where the guild and channel do not exist. The claim stores the next run before the send, so the waiting test saw its rule move, then counted 0 sends (`a_due_run_sends_one_copy_and_moves_on`, left 0, right 1). Root cause: tests that share one database also shared one global work queue. It was not a minute boundary. *Avoid:* a test that calls `tick` holds `TICKING` from its first insert to its last check. A new test that ticks takes the same lock.

### Dashboard tests shared a guild id base and failed with a duplicate key.

`g3_handler_tests::setup(base)` uses `base + pid`; bases (`9_884`, `9_893`, `9_894`) were used by two or three tests of the same process, so parallel tests wrote the same `guild_config` row (`guild_config_pkey` violation). *Avoid:* a new `setup(base)` takes a base no other call uses; `grep -rhoE 'setup\(\s*[0-9_]{10,}' crates/dashboard/src | sort | uniq -d` must print nothing.

### The job line retry tests failed in a full run and passed alone.

The workers of `job_line_tests` claim the jobs of every server. Tests that end without removing their jobs (`permit_sync`, `giveaway_end`, `owner_check` rows of other servers) leave rows in the test database, and a local database keeps them from run to run. The heavy lane has 4 places and runs one server's jobs at a time, so 150 old rows kept the places busy and the retry of `a_failed_heavy_job_is_tried_again_in_seconds` came after 56 s instead of under 15 s. A fresh CI database shows it less. *Avoid:* `second_try` first deletes rows whose `run_at` is more than a minute old; it leaves rows of tests that run now. A new test that starts the workers and measures a time does the same. The job line itself is not at fault.

### The test Discord gave every posted message the same id

`embeds: list shows no Sent icon` failed in every local sweep. The mock Discord (`tests/e2e/mock_discord.py`) answered each posted message with id 1. The Sent log delete clears the list's Sent mark when the deleted copy is the newest one, by its message id. So the delete of an old copy also cleared the mark of the newer copy. In Discord every message has its own id. *Avoid:* the mock gives each made thing (message, role, channel) an id of its own, as Discord does. A test that seeds a row by hand uses an id that the mock does not give. *Check:* the `embeds` part of `tests/e2e/dashboard.js` sends a copy again, deletes the old copy, and then reads the Sent icon in the list.

### Tickets tests failed with a duplicate channel id in CI, on branches that did not touch tickets.

The mock gave every channel made with POST /guilds/{id}/channels the id 610, and `tickets.channel_id` is unique over all guilds, so two tests that opened a ticket at the same time saved the same id (the one-in-several flake behind `tickets_channel_id_key`). *Avoid:* a channel the mock makes gets an id from the test's own base (`T::new` sets `next_channel` to `base + 610`); a test that needs the id writes `t.base + 610`, never `610`. Set `next_channel` by hand only to a number under the test's own base. *Check:* `test_support::number_tests::a_made_channel_id_comes_from_the_test_base` fails on a `next_channel` that is set without `base`. The test failed four times on 2026-12-13 (on main too) before the cause was found, because each fail was taken as chance and run again.

### Two bot tests used the same guild number, or a mock channel answered with an id an older test had left rows for, and a test read another test's channel.

The mock Discord handed out one fixed id for every created channel, and the numbers 886 and up were not unique. Why: a test's guild id comes from its number, and the temporary voice rows are keyed by channel id. How to avoid it: take a number nobody uses (search `T::new(` first), and let the mock count up (`next_channel`) so two created channels never share an id.

### Two database tests with the same server base failed now and then in CI.

`g3_handler_tests::setup(base)` makes the server id `base + process id`, and tests run as threads of one process, so two tests with one `base` share one server. The cleanup of one (`delete from feeds where guild_id = ...`) deleted the other's feed in the middle of its run: `refused_calls_are_counted_only_for_known_feeds` then got `("secret", 1, false)` instead of `("off", 2, false)`, because the second call found no feed and counted nothing. It passed alone and in most runs, since the window is short. Proved by running the same test with that delete added before its second call: same values as the CI log. *Avoid:* every `setup(...)` call has its own base, and the test `api::g3_handler_tests::every_test_server_has_its_own_base` fails when a base is used twice (it reads the source files). A new database test takes a base no other test uses.

### Two DB tests shared a guild id and one purged the other's rows.

A new test in `cases.rs` took `5_100_000_000 + pid`, the base `db.rs` uses for a `purge_guild` test, so its cases vanished mid-test about one run in four. The same for a shared helper offset: in `core/src/giveaways.rs` two tests passed `db(7)` and one deleted the other's giveaway. *Avoid:* before a DB test picks a guild id base, search the crate for that number; a test that passes alone and fails in the full run has a neighbour writing its rows. List offsets in use (`grep -o 'db([0-9]*)'`) before you take one.

### Two DB tests used the same guild id.

Both took `9_300_000_000 + pid`, ran at once in one process and saw each other's config versions, so `history_keeps_newest_200_versions` failed now and then (`6_100_000_000` was also used twice in the bot crate). *Avoid:* give each DB test its own base (`grep -rn '_000_000_000 +' crates/` before picking one) and delete its rows at the end.

### Two setup tests used one server

`a_run_cut_at_any_call_goes_on_and_makes_nothing_twice` takes one server for each write of a setup, number 100 and up. Another test used number 101. A new world first deletes what its server had, so now and then the run of the cut test was gone in the middle, with the state "none".

*Avoid:* a server number belongs to one test, also when a test takes a range of them. `World::new` fails when a number is used twice, so the full run says it each time and not by chance.

*Check:* the message "two tests use world" in a full run of the dashboard tests.

### Two test files gave `T::new` the same numbers.

`lifecycle_tests` and `quarantine_tests` both used 70-81; the number picks the guild ids, so parallel tests shared a guild and one `cleanup` could delete the other's config. *Avoid:* `T::new(n)` numbers are unique across all test files (h2 tests use 150-199; the base is `pid * 10_000 + n * 10`, so `n` stays below 1000); grep `T::new(` before picking one.

### Two tests in one binary used the same test server id.

Test ids are `<base> + std::process::id`, so two tests with the same base get the same id, and in a parallel run both insert `guild_config` version 1 (`duplicate key`, a random red check). Nine bases were used twice (dashboard `api.rs` 9_884_000_000, `mcp.rs`/`api.rs`, `ops.rs`/`api.rs`, `embeds.rs`/`update.rs`, `mcp.rs`/`channels.rs`; bot `lockdown.rs`/`tickets`, `antinuke.rs`/`slowmode.rs`, `antinuke.rs`/`joingate.rs`; core `sections.rs`/`tests/db.rs`). *Avoid:* grep a new base first (`grep -rn "<base>" crates`) and use it once per crate.

### Two tests ran the same global sweep at once and deadlocked.

`persondata::sweep_kept` finishes every done delete request in one transaction (cases, then reports, appeals and tickets, then cases again). The two datareq tests (978, 979) each called it and each held rows the other wanted (40P01). Production runs one sweep an hour, so only tests collided. *Avoid:* tests that call a job working on the whole table and holding locks across statements take turns on one static `tokio::sync::Mutex` (`datareq::tests::SWEEP`).

### Two tests with the same number met in one database.

The test number picks a test's guild and channel ids. The panel test used 951, which the invites test used too, so both made a ticket with the same channel id and the second failed with `tickets_channel_id_key` in CI (it passed locally by luck). *Avoid:* a new test takes a number no other test uses (`grep -rhoE "(T::new|with_limiter)\([0-9]+" crates | grep -oE "[0-9]+$" | sort -un` lists the used ones; 907 to 939 were free on 2026-12-13).
