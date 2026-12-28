#!/usr/bin/env bash
# One-command stack check for a cloud/CI box with no Discord credentials: local Postgres, workspace
# tests against it, dashboard + mock Discord, headless-browser sweep of every page.
# Needs: postgresql-16, cargo, trunk (+ wasm32 target), node with playwright. Run from the repo root.
set -euo pipefail
cd "$(dirname "$0")/../.."
# This box's own Postgres when DATABASE_URL is unset. A set one must name a scratch database: the
# tests and the e2e suite delete rows (same rule as `db::test_url` in the Rust tests).
if [ -z "${DATABASE_URL:-}" ]; then
  export DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres BRIM_TEST_DB=1
fi
db_name=${DATABASE_URL%%\?*}; db_name=${db_name##*/}
if [[ $db_name != *_test && ${BRIM_TEST_DB:-} != 1 ]]; then
  echo "DATABASE_URL names the database '$db_name': run only on a database whose name ends in _test, or set BRIM_TEST_DB=1" >&2
  exit 1
fi
export DISCORD_API_BASE=http://127.0.0.1:9100 DASHBOARD_URL=http://127.0.0.1:8080
export DISCORD_CLIENT_ID=1 DISCORD_CLIENT_SECRET=x DISCORD_TOKEN=mock BIND=127.0.0.1:8080
export DASHBOARD_DIST=crates/dashboard/ui/dist

# Skipped when Postgres is already reachable (CI service container).
if ! pg_isready -q -h localhost; then
  pg_lsclusters | grep online > /dev/null || { pg_ctlcluster 16 main start; sleep 3; }
  su postgres -c "psql -qc \"alter user postgres password 'postgres'\""
fi

# The browser tests wait before they read and record frames only through motion.js (seconds, not a build).
node tools/e2e-lint.mjs
# The strict mock Discord refuses what the real one refuses (seconds).
python3 -B -m unittest discover -q -s tests/e2e/strict -t tests/e2e
[ -n "${SKIP_UNIT:-}" ] || cargo test --workspace
# The Update page reads the mock's fixed release list, never the real one (mock_github.py).
export BRIM_GITHUB_API=$DISCORD_API_BASE/github/
# The web app builds while the dashboard server builds below, so the two builds overlap.
ui=
# A web app built from other sources is built again: a stale one hides the page changes under test.
# The mark is the hash of every file the build reads (tools/ui-inputs.mjs), taken before the build.
inputs=$(node tools/ui-inputs.mjs)
if [ ! -f $DASHBOARD_DIST/index.html ] || [ "$(cat $DASHBOARD_DIST/.inputs 2> /dev/null)" != "$inputs" ]; then
  (cd crates/dashboard/ui && trunk build --release && echo "$inputs" > dist/.inputs) & ui=$!
fi

# The permission matrix runs at the same time as dashboard.js, on its own database, dashboard and
# mock (each counts what its mock was sent), so neither sees the other's rows. DEEP=1 runs all of
# deep.js after dashboard.js on one database, as before.
matrix_db=${DATABASE_URL%/*}/matrix_$db_name
# A third stack shows every page as every level and at three window widths (the pages and widths
# parts of deep.js), after a real 1-click setup (the extras part), at the same time as the two above.
view_db=${DATABASE_URL%/*}/view_$db_name
python3 tests/e2e/mock_discord.py & mock=$!
python3 tests/e2e/mock_discord.py 9101 & mock2=$!
mock3=
[ -n "${DEEP:-}" ] || { python3 tests/e2e/mock_discord.py 9102 & mock3=$!; }
cargo build -q --release -p brim-dashboard
[ -z "$ui" ] || wait "$ui"
target/release/brim-dashboard & dash=$!
dash2= dash3=
trap 'kill $mock $mock2 $mock3 $dash $dash2 $dash3 2>/dev/null' EXIT
up() { for _ in $(seq 600); do curl -s "$1/api/me" -o /dev/null -w "%{http_code}" | grep 401 > /dev/null && return; sleep 1; done; echo "$1 did not answer in 10 minutes" >&2; return 1; }
up $DASHBOARD_URL
# The second dashboard starts only after the first has run its migrations. Roles belong to the whole
# Postgres server, not to one database, so two migration runs at once on two databases can both
# create the same role (migration 2700) and one of them fails.
if [ -z "${DEEP:-}" ]; then
  psql "$DATABASE_URL" -q -c "drop database if exists matrix_$db_name" -c "create database matrix_$db_name"
  DATABASE_URL=$matrix_db DISCORD_API_BASE=http://127.0.0.1:9101 DASHBOARD_URL=http://127.0.0.1:8081 BIND=127.0.0.1:8081 \
    target/release/brim-dashboard & dash2=$!
  up http://127.0.0.1:8081
  psql "$DATABASE_URL" -q -c "drop database if exists view_$db_name" -c "create database view_$db_name"
  DATABASE_URL=$view_db DISCORD_API_BASE=http://127.0.0.1:9102 DASHBOARD_URL=http://127.0.0.1:8082 BIND=127.0.0.1:8082 \
    target/release/brim-dashboard & dash3=$!
  up http://127.0.0.1:8082
fi

# dashboard.js counts rows of these tables, so a second run on the same database starts clean.
# The bot saves the buttons it adds under its messages at start; the mock has no bot, so seed the Enter button.
psql "$DATABASE_URL" -q -c "insert into bot_previews (id, messages) values (true, '{\"buttons\": {\"giveaway.running\": [{\"type\": 1, \"components\": [{\"type\": 2, \"style\": 1, \"label\": \"Enter\", \"custom_id\": \"gw:e:1\", \"emoji\": {\"name\": \"🎫\"}}]}], \"giveaway.winners\": [{\"type\": 1, \"components\": [{\"type\": 2, \"style\": 3, \"label\": \"Claim\", \"custom_id\": \"gw:c:1\", \"emoji\": {\"name\": \"🏆\"}}]}]}}') on conflict (id) do update set messages = excluded.messages"
psql "$DATABASE_URL" -q -c "delete from message_sends; delete from message_rules; delete from sticky_msgs; delete from scheduled_jobs where kind = 'case_log'"
# dashboard.js finds its message by the name "e2e"; a message left by an earlier run has the same name.
psql "$DATABASE_URL" -q -c "delete from embeds where guild_id in (100000000000000001, 100000000000000002)"
# dashboard.js adds a GitHub webhook feed each run; the server keeps a limited number of feeds.
psql "$DATABASE_URL" -q -c "delete from feeds where source_name = 'e2e/webhook-feed'"
# The server list reads where the bot is from the bot's own table; the mock has no bot, so seed both mock servers.
psql "$DATABASE_URL" -q -c "insert into guild_owners (guild_id, owner_id) values (100000000000000001, 200000000000000001), (100000000000000002, 200000000000000001) on conflict (guild_id) do update set owner_id = excluded.owner_id"
# The bot's start test marks every server it does not hold as left, so on a database the unit tests
# used the seeded servers can be marked left. They are not: the mock holds them.
psql "$DATABASE_URL" -q -c "delete from guild_left where guild_id in (100000000000000001, 100000000000000002)"
if [ -n "${DEEP:-}" ]; then
  # The mock's owner is the guild owner, so the dashboard grants owner level without any seed data.
  node tests/e2e/dashboard.js
  # Every page as every level and every control (~1 h).
  psql "$DATABASE_URL" -q -f tests/e2e/levels.sql
  node tests/e2e/setup.js
  node tests/e2e/deep.js
  exit
fi
# Every write route for every access level always runs (the fast part of deep.js).
psql "$matrix_db" -q -f tests/e2e/levels.sql
# After it, on the same stack, putback.js sets back a change in every settings field.
( export DATABASE_URL=$matrix_db DISCORD_API_BASE=http://127.0.0.1:9101 DASHBOARD_URL=http://127.0.0.1:8081 E2E_OUT=${E2E_OUT:-/tmp/e2e}/matrix
  rc=0; DEEP_ONLY=matrix,proofs,fixall node tests/e2e/deep.js || rc=$?; node tests/e2e/putback.js || rc=$?; exit $rc ) > /tmp/e2e-matrix.log 2>&1 & matrix=$!
# The pages and widths parts on the third stack: the checks that showed faults only in the night run
# (a read-only page with no note, text out of its card after a 1-click setup), in two processes.
view() { DATABASE_URL=$view_db DISCORD_API_BASE=http://127.0.0.1:9102 DASHBOARD_URL=http://127.0.0.1:8082 "$@"; }
out=${E2E_OUT:-/tmp/e2e}
psql "$view_db" -q -f tests/e2e/levels.sql
# The rows that only the page sweep makes (a feed, a case, a note, a message), so the widths check sees them too.
psql "$view_db" -q -f tests/e2e/rows.sql
( view node tests/e2e/setup.js && view env E2E_OUT=$out/extras DEEP_ONLY=extras node tests/e2e/deep.js && { view env E2E_OUT=$out/pages DEEP_ONLY=pages node tests/e2e/deep.js & p=$!; o=0; view env E2E_OUT=$out/widths DEEP_ONLY=overflow node tests/e2e/deep.js || o=$?; wait $p && [ $o -eq 0 ]; } ) > /tmp/e2e-view.log 2>&1 & pages=$!
sweep=0; node tests/e2e/dashboard.js || sweep=$?
node tests/e2e/update_bar.js || sweep=$?
node tests/e2e/replay.js || sweep=$?
node tests/e2e/unsaved.js || sweep=$?
node tests/e2e/pageload.js || sweep=$?
deep=0; wait $matrix || deep=$?
cat /tmp/e2e-matrix.log
view_rc=0; wait $pages || view_rc=$?
cat /tmp/e2e-view.log
echo "The pages: exit $sweep. Matrix, proofs, Fix all and the changes set back: exit $deep. Setup, the real 1-click setup, every page as every level and the widths: exit $view_rc."
[ "$sweep" -eq 0 ] && [ "$deep" -eq 0 ] && [ "$view_rc" -eq 0 ]
