#!/usr/bin/env bash
# Daily dump, age-encrypted: keep 7 local copies, upload them to RCLONE_REMOTE (DEPLOY.md section 8).
set -euo pipefail
cd "$(dirname "$0")/.."
# The dump holds 2FA secrets and session tokens: only the owner may read it.
umask 077
# Only these values, read as text: sourcing .env as shell breaks on (or runs) values with
# spaces, `&`, `;` or `$(`.
env_val() { [ -f .env ] && grep -E "^$1=" .env | tail -n 1 | cut -d= -f2- | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'$/\1/" || true; }
BACKUP_DIR=${BACKUP_DIR:-$(env_val BACKUP_DIR)}
RCLONE_REMOTE=${RCLONE_REMOTE:-$(env_val RCLONE_REMOTE)}
RCLONE_CONFIG_DIR=${RCLONE_CONFIG_DIR:-$(env_val RCLONE_CONFIG_DIR)}
BACKUP_AGE_RECIPIENT=${BACKUP_AGE_RECIPIENT:-$(env_val BACKUP_AGE_RECIPIENT)}
dir=${BACKUP_DIR:-$HOME/brim-backups}
# The updater runs this daily and marks each start in .timer: a start in another way (an old cron line)
# does nothing while that mark is under 2 days old, so the backup does not run twice.
if [ -z "${BACKUP_TIMER:-}" ] && [ -n "$(find "$dir/.timer" -mtime -2 2> /dev/null)" ]; then
  exit 0
fi
mkdir -p "$dir"
file=$dir/$(date +%F).sql.gz
# What the Overview shows (DEPLOY.md section 8): one row in the database with times and a fixed word,
# never a file name, bucket, key or error text. The row is written as the database owner (the bot and
# the dashboard only read it). A failed write never fails the backup.
local_ok=false off_ok=false off_on=false problem=dump_failed
note() {
  docker compose exec -T postgres psql -U brim brim -q -v ON_ERROR_STOP=1 -c "
    INSERT INTO db_backup_status (id, ran_at, local_at, off_at, off_on, problem)
    VALUES (true, now(), CASE WHEN $local_ok THEN now() END, CASE WHEN $off_ok THEN now() END, $off_on, '$problem')
    ON CONFLICT (id) DO UPDATE SET ran_at = now(), off_on = $off_on, problem = '$problem',
      local_at = CASE WHEN $local_ok THEN now() ELSE db_backup_status.local_at END,
      off_at = CASE WHEN $off_ok THEN now() ELSE db_backup_status.off_at END" > /dev/null 2>&1 < /dev/null || true
}
# A failed dump or encryption leaves no half file behind. Every way out, a failure too, notes its result.
trap 'rm -f -- "$dir"/*.tmp; note' EXIT
dump() { docker compose exec -T postgres pg_dump --clean --if-exists -U brim brim | gzip; }
# security review and owner decision 2026-11-19: once BACKUP_AGE_RECIPIENT is set, every copy, the local
# ones too, is age-encrypted to a public key whose private key the owner keeps off the server, so a
# copy of the backup folder (with data deleted since), the provider account or a stolen rclone
# config cannot read it. The dump is encrypted in the pipe; only on the day of the
# monthly restore test is a plain file written first (mode 600), and it is removed once encrypted.
plain=
# A key age refuses (a typo) also gives a plain copy, not none.
[ -n "${BACKUP_AGE_RECIPIENT:-}" ] && command -v age > /dev/null \
  && age -r "$BACKUP_AGE_RECIPIENT" < /dev/null > /dev/null 2>&1 || plain=1
# The monthly restore test runs on the dump before it is encrypted, so the server needs no private key.
monthly=
[ "$(date +%d)" != 01 ] || monthly=1
failed=
if [ -z "$plain$monthly" ]; then
  file=$file.age
  dump | age -r "$BACKUP_AGE_RECIPIENT" > "$file.tmp"
else
  dump > "$file.tmp"
  [ -z "$monthly" ] || scripts/restore-test.sh "$file.tmp" >> "$dir/restore-test.log" 2>&1 \
    || failed="the monthly restore test failed (see $dir/restore-test.log)"
  if [ -z "$plain" ]; then
    age -r "$BACKUP_AGE_RECIPIENT" -o "$file.age.tmp" "$file.tmp"
    rm -f -- "$file.tmp"
    file=$file.age
  fi
fi
mv "$file.tmp" "$file"
local_ok=true problem=none
[ -z "$failed" ] || problem=restore_test_failed
find "$dir" \( -name '*.sql.gz' -o -name '*.sql.gz.age' \) -mtime +7 -delete
if [ -n "$plain" ]; then
  problem=not_encrypted
  [ -z "${RCLONE_REMOTE:-}" ] || off_on=true
  # Without the key a plain copy is still made (backups never stop), and cron reports it every day.
  why="BACKUP_AGE_RECIPIENT is not set"
  if [ -n "${BACKUP_AGE_RECIPIENT:-}" ]; then
    why="age is not installed (sudo apt install age)"
    ! command -v age > /dev/null || why="BACKUP_AGE_RECIPIENT is not a valid age public key (age1...)"
  fi
  echo "$why: $file was saved UNENCRYPTED and nothing was uploaded (DEPLOY.md section 8)" >&2
  [ -z "$failed" ] || echo "Also, $failed" >&2
  exit 1
fi
# The remote is optional: without RCLONE_REMOTE only the local copies are kept.
if [ -n "${RCLONE_REMOTE:-}" ]; then
  off_on=true
  kept=$problem
  problem=upload_failed
  # The image is pinned by digest in docker-compose.yml (it reads the dumps and holds the remote's
  # credential). No delete here: the remote's own lifecycle rule removes copies after 30 days,
  # and its object lock stops anyone, this key included, from deleting them earlier. rclone skips
  # copies the remote already has, so a copy a failed day could not send goes with the next one.
  docker compose run --rm --no-deps -T -v "${RCLONE_CONFIG_DIR:-$HOME/.config/rclone}:/config/rclone" -v "$dir:/data:ro" \
    rclone copy /data "$RCLONE_REMOTE" --include '/*.sql.gz.age'
  # The copy's exit code is not enough: the time of the last off-site copy is noted only when the
  # remote lists today's file (rclone copy has already compared size and checksum).
  docker compose run --rm --no-deps -T -v "${RCLONE_CONFIG_DIR:-$HOME/.config/rclone}:/config/rclone" \
    rclone lsf "$RCLONE_REMOTE" --include '/*.sql.gz.age' | grep -xF -- "$(basename "$file")" > /dev/null \
    || { echo "The remote does not list $(basename "$file") after the upload" >&2; exit 1; }
  off_ok=true problem=$kept
fi
[ -z "$failed" ] || { echo "$file was saved, but $failed" >&2; exit 1; }
