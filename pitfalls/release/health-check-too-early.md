# A wait ended before the service was ready, or a sign of life was missed

When: A script or page waits for Postgres, a schema, an updater heartbeat or a run.
Do: Ask over TCP (`pg_isready -h 127.0.0.1`). Wait for the tables that are written. Count a run in work as a sign of life. Fail a row that nobody works on.
Why: Another sign, near in time, was used for "ready".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### A Postgres healthcheck passed before Postgres was up.

On a fresh volume the postgres image first runs a temporary server that listens only on its socket, runs the init scripts, then stops it and starts the real one. `pg_isready` over the socket passed on the temporary server, so the next `psql` hit the gap. *Avoid:* every Postgres healthcheck (CI services, `docker-compose.yml`, e2e compose files) uses `pg_isready -h 127.0.0.1`; the temporary server does not listen on TCP.

### An update could stay "running" forever.

`updater.sh` has no `set -e` (its loop must survive), so when Postgres was briefly unreachable while `finish` ran, the row stayed `running`, the dashboard polled forever and hid "Update now" until the updater restarted. *Avoid:* runs happen one at a time inside the loop, so the loop fails any row still `running` every 30 s with an error that says the end could not be recorded.

### The new updater's first heartbeat failed on the old schema.

The updater waits only for Postgres to be healthy, not for the bot, which runs the migrations, so its first heartbeat wrote `updater_seen.sha` before migration 4014 added it (`ERROR: column "sha" ... does not exist`). *Avoid:* a container that does not run the migrations itself waits at start until the tables and columns it writes exist (`updater.sh` polls `select ... limit 0`); `tests/e2e/updater.sh` starts the updater before the schema and fails on any ERROR line.

### The Update page said the updater was not running right after an update.

The updater writes its heartbeat only in its idle loop, about every 30 seconds, and writes none while it runs an update. The dashboard called it "not running" when the heartbeat was over 90 seconds old. An update takes over a minute, so the answer at "done" came while the heartbeat was stale, and the page stops its polls when a run ends: the warning stayed until a reload. *Avoid:* the dashboard counts the updater's own work as a sign of life: a run it holds (a step started within the longest step time) and a run it ended in the last 90 seconds (only the updater sets `step_started_at`). The commit it reports counts when it came with the last heartbeat, not by its own age. *Check:* the DB test `start_needs_the_bot_owner_2fa_a_new_updater_a_published_build_and_no_other_run` in `crates/dashboard/src/update.rs` holds a stale heartbeat just after an update (running, with its commit) and an updater that is really gone (not running).
