# Two migration runs met on one Postgres server

When: A test or script makes a database or starts a second service.
Do: A test database of the dashboard goes through `db_named`, a bot test through `connect_alone`. Start the second service after the first is up. Role changes run again on "tuple concurrently updated". Try role setup on a new server.
Why: Roles belong to the whole server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database, tests.

## Cases

### A role setup that never committed passed every local run.

`set_mcp_password` wrote the password outside its transaction, with no commit, so the role was rolled back. Locally the role still existed from earlier runs, because roles belong to the whole Postgres server, not to the dropped test database. CI (new server each run) failed. *Avoid:* test role setup on a fresh Postgres server (`docker run postgres:16`), not only a fresh database. Run every statement of a transaction through `&mut *tx` up to `commit`.

### The e2e run failed at random when two dashboards ran their migrations at once.

`tests/e2e/run.sh` started the permission matrix dashboard on its own database while the main dashboard still ran its migrations on another database of the same Postgres server. Both connect as the superuser, so both run the migrations. The sqlx migration lock holds only inside one database, but roles belong to the whole server: both runs of migration 2700 found no `tommybot_mcp` role and created it, and one failed with a duplicate key on `pg_authid_rolname_index`. The matrix dashboard stopped, its database had no tables, and the matrix and proofs checks failed. A real server has one database and only the bot runs the migrations, so it cannot hit this. *Avoid:* never start two migration runs at once on two databases of one Postgres server. In `run.sh` the second dashboard starts after the first answers; the `secure.rs` tests migrate the main test database before they make and migrate their own. Do not fix it by editing migration 2700 (checksums).

### Two new databases changed the same role at the same time

Some tests make a database of their own and run every migration in it. Migration 2700 changes a database role, and all databases of a Postgres server share the roles. When two such tests started together, Postgres refused one with "tuple concurrently updated", and that test failed now and then. The migration lock did not help, as it is one lock per database.

*Avoid:* a test connects through `connect_alone` (crates/bot/src/test_support.rs), which lets one connect at a time.

*Check:* `two_new_databases_at_once` (crates/bot/src/left_tests.rs).

### Two starts altered the same old role at once and one failed with "tuple concurrently updated".

`lock_old_roles` (`crates/core/src/db.rs`) runs on every `connect` and does `ALTER ROLE tommybot_dashboard NOLOGIN PASSWORD NULL` when a role may still log in. Two connects at the same moment (two test threads, or the bot, dashboard and MCP starting together after a rollback) both found it able to log in and both altered it; Postgres fails the second with `tuple concurrently updated`. The test mutex `ROLE_TESTS` only held for tests that took it, and an advisory lock cannot help because roles belong to the whole server, not one database. CI `check` failed on main 0a48bf6 once, the same tree passed an hour earlier. *Avoid:* an `ALTER ROLE` (or any change to a server-wide object) that many starts can run asks again on that exact error (`lock_old_roles` tries up to 9 times with a short pause); the test `old_roles_are_locked_by_many_starts_at_once` locks the role from 8 starts, 5 rounds, and fails without the retry.

### Two test databases were migrated at the same time.

The 2FA reset test made its own database next to the one of the Secure my account test, and both ran their migrations at once. Roles belong to the whole Postgres server, so migration 2700 failed with "tuple concurrently updated". *Avoid:* a test that makes its own database goes through `db_named` in `crates/dashboard/src/secure.rs`, which migrates the main test database first and makes one database at a time. *Check:* `cargo test secure::` runs both tests together.
