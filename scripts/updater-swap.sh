#!/bin/sh
# Puts a new updater in place of the running one, after an update that the old updater finished.
# scripts/updater.sh starts it in a container of its own image (the updater that just worked), so it
# lives on while the updater container is made new:
#   updater-swap HOST_DIR NEW_SHA OLD_IMAGE REF
# HOST_DIR: the Brim folder on the server, mounted at the same path. NEW_SHA: the commit the new
# updater must report in its heartbeat. OLD_IMAGE: the image id of the running updater. REF: the tag
# compose runs, which points at the new updater image now.
# The new updater must send its heartbeat with NEW_SHA within SWAP_SECS (120). If it does not, REF
# points back at OLD_IMAGE and the old updater starts again, so a failed swap leaves a working updater.
set -u
dir=$1 new=$2 old=$3 ref=$4
DC="docker compose --project-directory $dir -f $dir/docker-compose.yml"
q() { psql "$DATABASE_URL" -Atq -v ON_ERROR_STOP=1 "$@"; }

# The old updater ends its loop after the run; give it the moment to write its last row.
sleep 2
since=$(q -c "select now()") || since=
# The status is compose's, not tail's.
up() {
  out=$($DC up -d --no-deps --no-build --force-recreate updater 2>&1)
  rc=$?
  echo "$out" | tail -n 3
  return $rc
}
echo "starting the new updater ($(echo "$new" | cut -c1-7))"
up
i=0
while [ "$i" -lt "${SWAP_SECS:-120}" ]; do
  # psql only fills :'vars' in stdin, never in -c.
  ok=$(q -v sha="$new" -v since="${since:-1970-01-01}" <<'SQL' 2> /dev/null
select count(*) from updater_seen where sha = :'sha' and sha_at >= :'since'::timestamptz;
SQL
)
  [ "$ok" = 1 ] && { echo "the new updater runs"; exit 0; }
  sleep 2
  i=$((i + 2))
done
echo "the new updater sent no heartbeat in ${SWAP_SECS:-120} s; starting the old one again"
docker tag "$old" "$ref" && up && echo "the old updater runs again"
exit 1
