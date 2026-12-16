#!/bin/sh
# Runs in the updater container. Waits for an update request from the dashboard (a queued row in
# update_runs), pulls exactly the release the bot owner approved there (by image digest) for bot,
# dashboard and the MCP server when it runs, moves the server folder (compose file, scripts) to the
# commit of that release, recreates the services, checks they stay up, and rolls back to the previous
# folder and images if anything fails. Then it puts the new updater in its own place
# (scripts/updater-swap.sh). Progress goes to the same row for the dashboard.
set -u
DC="docker compose --project-directory /project -f /project/docker-compose.yml"
OLD=/tmp/old-images

q() { psql "$DATABASE_URL" -Atq -v ON_ERROR_STOP=1 "$@"; }
# The role and database from DATABASE_URL (postgres://user:pass@host:port/db), not fixed names.
DB_USER=${DATABASE_URL#*://}; DB_USER=${DB_USER%%[:@]*}
DB_NAME=${DATABASE_URL##*/}; DB_NAME=${DB_NAME%%\?*}
# Where the release's files come from. Only the commit named by the signed images is ever checked out.
GIT_URL=${GIT_URL:-https://github.com/${BRIM_REPO:-thomkr01/Brim}.git}
G="git -C /project -c safe.directory=/project"
# The commit the folder was on before this run, when the run moved it (for the rollback).
MOVED=
# The other services the run started on the new files (the rollback starts them on the old ones).
CHANGED=

# Starts step $1, recording how long the previous one took.
step() {
  q -v id="$RUN" -v n="$1" <<'SQL'
update update_runs set step = :n, step_started_at = now(),
  step_times = case when :n = 0 then '{}' else step_times || extract(epoch from now() - step_started_at)::int end
where id = :id;
SQL
}

# Ends the run with status $1 and message $2 (empty for none).
finish() {
  q -v id="$RUN" -v st="$1" -v err="$2" <<'SQL'
update update_runs set status = :'st', error = nullif(:'err', ''), finished_at = now(),
  step_times = case when :'st' = 'done' then step_times || extract(epoch from now() - step_started_at)::int else step_times end
where id = :id;
SQL
}

# Puts the images from before the update back under their tags and restarts on them. The old version
# is checked like the new one: it can crash too, for example on a migration it does not know.
rollback() {
  while read -r svc ref digest; do docker tag "${ref%:*}:rollback" "$ref"; done < "$OLD"
  # The folder back to its commit, and the other services back to its compose file.
  if [ -n "$MOVED" ]; then
    if $G checkout -q --detach "$MOVED" > /dev/null 2>&1; then
      own_files
      [ -z "$CHANGED" ] || $DC up -d --no-deps --no-build --pull never $CHANGED > /dev/null 2>&1
    else
      own_files
      set -- "$1 The Brim folder could not go back to its commit: run scripts/verify-release.sh on the server."
    fi
  fi
  if ! $DC up -d --no-deps --no-build --force-recreate $SVCS > /dev/null 2>&1; then
    finish failed "$1 Rolling back failed too: run 'docker compose up -d' on the server."
  elif settled; then
    finish rolled_back "$1 The previous version is running again."
  else
    finish failed "$1 The previous version does not start either: check 'docker compose logs $SVCS' on the server."
  fi
}

# Whether every updated service is running and has not restarted, and the dashboard answers.
healthy() {
  for svc in $SVCS; do
    c=$($DC ps -q "$svc")
    [ "$(docker inspect -f '{{.State.Running}} {{.RestartCount}}' "$c" 2> /dev/null)" = "true 0" ] || return 1
  done
  wget -q -T 5 -O /dev/null http://dashboard:8080/
}

# Up and answering within a minute, then still up 15 seconds later (catches crash loops).
# SETTLE_TRIES and SETTLE_SECS are set only by the updater test (tests/e2e/updater.sh), to wait less.
settled() {
  i=0
  until healthy; do
    i=$((i + 1))
    [ "$i" -lt "${SETTLE_TRIES:-30}" ] || return 1
    sleep 2
  done
  sleep "${SETTLE_SECS:-15}"
  healthy
}

# The check of GitHub's signed build record (attestation) for an image digest is scripts/attest.sh,
# the same file scripts/verify-release.sh uses: `signed NAME DIGEST DIR`. The updater checks it itself,
# so a queued row alone (the dashboard's database role can write one) can never install other bytes.
# The dashboard checks the record before it queues (crates/dashboard/src/update.rs `attests`), but it
# cannot check the Sigstore signature; this script does, with gh, before it pulls anything.
# shortcut: GitHub's list tells which records exist; the signature of each is checked here.
. "${ATTEST_LIB:-/usr/local/lib/attest.sh}"
# attested NAME DIGEST: prints the reason when the record is not valid.
attested() {
  wd=$(mktemp -d) || { echo "no temporary folder"; return 1; }
  signed "$1" "$2" "$wd"; r=$?
  rm -rf "$wd"
  return $r
}

rev() { docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$1" 2> /dev/null; }

. "${ENV_KEYS_LIB:-/usr/local/lib/env-keys.sh}"

# The services of the compose file the update does not install itself (Postgres, the tunnel).
others() { $DC config --services 2> /dev/null | grep -vxE 'bot|dashboard|mcp|updater|migrate'; }
# "service hash" of each service, from the files and .env as they are now.
hashes() { $DC config --hash '*' 2> /dev/null; }
# The other services whose part of the compose file or .env changed from hashes $1. Compared by the
# files, not by the containers: compose v5 recreates a container that compose v2 made (the image
# label differs), so an `up` of all of them restarted Postgres in the middle of the update.
changed() {
  now=$(hashes)
  for s in $(others); do
    line=$(printf '%s\n' "$now" | grep "^$s ")
    printf '%s\n' "$1" | grep -qxF "$line" || echo "$s"
  done
}

# Gives the tracked files, their folders and .git back to the folder's owner: git runs as root here,
# and the owner must keep using git and the scripts on the server.
own_files() {
  who=$(stat -c '%u:%g' /project/.git) || return 0
  chown -R "$who" /project/.git
  $G ls-files -z | (cd /project && xargs -0 -r chown -h "$who" 2> /dev/null)
  $G ls-tree -r -d -z --name-only HEAD | (cd /project && xargs -0 -r chown -h "$who" 2> /dev/null)
  return 0
}

# move_files COMMIT: the folder to COMMIT (the commit the signed images name), as
# scripts/verify-release.sh does. Prints why when it cannot; then the folder is as it was. git runs as
# root here, so the owner gets the files back on every way out.
move_files() {
  [ -d /project/.git ] || { echo "the Brim folder on the server is not a git clone"; return 1; }
  move_to "$1"; r=$?
  own_files
  return $r
}
move_to() {
  [ -z "$($G status --porcelain --untracked-files=no 2> /dev/null)" ] || { echo "a file in the Brim folder on the server was changed by hand (see git status there)"; return 1; }
  here=$($G rev-parse -q --verify HEAD) || { echo "git cannot read the Brim folder"; return 1; }
  [ "$here" = "$1" ] && return 0
  HOME=/tmp timeout 300 $G fetch -q --force --tags "$GIT_URL" > /dev/null 2>&1 || true
  if ! $G cat-file -e "$1^{commit}" 2> /dev/null; then
    HOME=/tmp timeout 300 $G fetch -q "$GIT_URL" "$1" > /dev/null 2>&1 || true
  fi
  [ "$($G rev-parse -q --verify "$1^{commit}" 2> /dev/null)" = "$1" ] || { echo "GitHub did not give the commit $(echo "$1" | cut -c1-7) of the release"; return 1; }
  $G checkout -q --detach "$1" 2> /dev/null || { $G checkout -q --detach "$here" > /dev/null 2>&1; echo "git could not move the Brim folder"; return 1; }
  MOVED=$here
  return 0
}

# Removes the volumes scripts/old-volumes.txt names, each only when no service of the compose file
# mounts it and no container uses it. Nothing else is deleted.
old_volumes() {
  [ -f /project/scripts/old-volumes.txt ] || return 0
  project=$($DC config 2> /dev/null | sed -n 's/^name: *\([a-z0-9_-]*\)$/\1/p' | head -n 1)
  [ -n "$project" ] || return 0
  # Every profile: a volume only a stopped optional service mounts is in use too. No list, no delete.
  used=$($DC --profile '*' config --volumes 2> /dev/null) || return 0
  [ -n "$used" ] || return 0
  used=$(printf '%s\n' "$used" | sed "s/^/${project}_/")
  grep -Ev '^(#|$)' /project/scripts/old-volumes.txt | while read -r v; do
    printf '%s\n' "$v" | grep -Eqx '[a-z0-9][a-z0-9_.-]*' || continue
    printf '%s\n' "$used" | grep -qxF "$v" && continue
    docker volume inspect "$v" > /dev/null 2>&1 || continue
    [ -z "$(docker ps -aq --filter "volume=$v")" ] || continue
    docker volume rm "$v" > /dev/null 2>&1 && echo "removed the old volume $v"
  done
}

# The Brim folder's path on the host (the source of this container's /project mount).
host_dir() { docker inspect -f '{{range .Mounts}}{{if eq .Destination "/project"}}{{.Source}}{{end}}{{end}}' "$(hostname)" 2> /dev/null; }

# swap_updater REF DIGEST SHA: after a healthy update, the checked new updater image (tag next) takes
# the place of this one through scripts/updater-swap.sh, run from this updater's own image.
swap_updater() {
  me=$(hostname)
  old=$(docker inspect -f '{{.Image}}' "$me") || return 0
  next="${1%:*}:next"
  [ "$(docker image inspect -f '{{.Id}}' "$next" 2> /dev/null)" = "$old" ] && return 0
  # A name for the running image, which loses its tag below.
  docker tag "$old" "${1%:*}:rollback" > /dev/null 2>&1
  [ -n "$(host_dir)" ] || { echo "no project folder mount: the updater is not replaced"; return 0; }
  docker tag "$next" "$1" || return 0
  if start_swap "$3" "$old" "$1"; then SWAPPING=$(($(date +%s) + ${SWAP_SECS:-120} + 60)); else docker tag "$old" "$1"; echo "the swap of the updater did not start: the old updater stays"; fi
}

# start_swap NEW_SHA OLD_IMAGE REF: starts scripts/updater-swap.sh in a container of OLD_IMAGE, which
# makes the updater container new from the compose file and .env (and puts OLD_IMAGE back under REF
# when the new one sends no heartbeat with NEW_SHA).
start_swap() {
  me=$(hostname) host=$(host_dir)
  [ -n "$host" ] || return 1
  # The network that reaches Postgres: Brim's private one, else the first.
  nets=$(docker inspect -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}} {{end}}' "$me")
  net=$(printf '%s\n' $nets | grep '_private$' | head -n 1)
  [ -n "$net" ] || net=$(printf '%s\n' $nets | head -n 1)
  docker rm -f brim-updater-swap > /dev/null 2>&1
  docker run -d --name brim-updater-swap --network "$net" -e DATABASE_URL -e SWAP_SECS \
    -v /var/run/docker.sock:/var/run/docker.sock -v "$host:$host" \
    --entrypoint /usr/local/bin/updater-swap "$2" "$host" "$1" "$2" "$3" > /dev/null
}

# An updater put in place by an older one has no backup folders: the older one did not write them.
# This one writes them into .env and starts again through the swap, so the compose file mounts them.
backup_folders() {
  [ -z "${BACKUP_DIR:-}" ] || return 0
  [ -f /project/.env ] || return 0
  made=$(write_folders) || { echo "the backup folders could not be written to .env"; return 0; }
  [ -n "$made" ] || return 0
  echo "wrote the backup folders into .env ($(echo $made)); the updater starts again with them"
  if start_swap "${BRIM_SHA:-dev}" "$(docker inspect -f '{{.Image}}' "$(hostname)")" "$(docker inspect -f '{{.Config.Image}}' "$(hostname)")"; then
    # Nothing more from this container: the swap makes it new, and its heartbeat would count as the new one's.
    while :; do sleep 60; done
  fi
  echo "the updater could not start again: the daily backup starts after the next update"
}

# Writes the backup folders into .env when missing (host_paths), only when the Brim folder is in a home
# folder (/home/<name>/<folder> or /root/<folder>): elsewhere the owner's home is not known. Makes
# each missing folder on the host for the Brim folder's owner, so Docker does not make it for root.
# Prints the names it wrote.
write_folders() {
  host=$(host_dir)
  home=$(dirname "$host")
  case $home in /root | /home/*) ;; *) return 0 ;; esac
  case ${home#/home/} in */*) return 0 ;; esac
  made=$(host_paths /project "$home") || return 1
  own=$(stat -c '%u:%g' /project)
  for k in BACKUP_DIR RCLONE_CONFIG_DIR; do
    d=$(env_get /project $k)
    case $d in "$home"/*) ;; *) continue ;; esac
    # The home folder mounted, each missing part made and given to the owner.
    docker run --rm -v "$home:/h" --entrypoint sh "$(docker inspect -f '{{.Image}}' "$(hostname)")" -c \
      'p=/h; IFS=/; for c in $1; do [ -n "$c" ] || continue; p=$p/$c; [ -d "$p" ] || { mkdir "$p" && chown "$2" "$p"; } || exit 1; done' \
      _ "${d#"$home"/}" "$own" > /dev/null 2>&1 || return 1
  done
  [ -z "$made" ] || echo "$made"
}

run() {
  step 0
  # A daily backup that runs goes to its end first: the update moves its scripts.
  [ -z "$BPID" ] || backup_end
  MOVED=
  CHANGED=
  # The build the owner approved: its commit, and the digest of each image (resolved and checked
  # against GitHub's signed build record by the dashboard). Nothing else is ever pulled.
  target=$(q -v id="$RUN" <<'SQL'
select coalesce(target_sha, '') from update_runs where id = :id and target_sha ~ '^[0-9a-f]{40}$';
SQL
)
  [ -n "$target" ] || { finish failed "This update names no approved build (it was started from an older dashboard). Nothing was changed. Reload the Update page and start it again."; return; }
  SVCS="bot dashboard"
  # The MCP server is optional (compose profile mcp): updated with the rest only while it runs, so a
  # stopped one is never started (and never fails the health check).
  [ -n "$($DC ps -q --status running mcp 2> /dev/null)" ] && SVCS="$SVCS mcp"
  : > "$OLD"
  for svc in $SVCS; do
    c=$($DC ps -aq "$svc")
    [ -n "$c" ] || { finish failed "The $svc container was not found. Start Brim with docker compose first."; return; }
    ref=$(docker inspect -f '{{.Config.Image}}' "$c")
    # A pinned tag names one build; moving it to another would make it lie.
    [ "${ref##*:}" = latest ] || { finish failed "BRIM_TAG (or TOMMYBOT_TAG) is set in .env on the server, so $svc runs a pinned version. Remove that line and run docker compose up -d, then update again. Nothing was changed."; return; }
    digest=$(q -v id="$RUN" -v svc="$svc" <<'SQL'
select coalesce(digests ->> :'svc', '') from update_runs where id = :id and digests ->> :'svc' ~ '^sha256:[0-9a-f]{64}$';
SQL
)
    [ -n "$digest" ] || { finish failed "The approved build has no image digest for $svc. Nothing was changed. Reload the Update page and start it again."; return; }
    why=$(attested "${ref%:*}" "$digest") || { finish failed "The $svc image of the approved build is not installed: $why. Nothing was changed."; return; }
    # A named copy of the running image, since the new one takes its tag (and the old may be deleted).
    docker tag "$(docker inspect -f '{{.Image}}' "$c")" "${ref%:*}:rollback" || { finish failed "Could not save the $svc image for a rollback."; return; }
    echo "$svc $ref $digest" >> "$OLD"
  done
  dref=$(awk '$1 == "dashboard" { print $2 }' "$OLD")
  if [ "$target" = "$(rev "${dref%:*}:rollback")" ]; then
    finish failed "The approved build ($(echo "$target" | cut -c1-7)) is the version already running. Nothing was changed."
    return
  fi

  step 1
  # Only the newest 10 releases, as the Update page offers. The updater checks it itself: a row in
  # update_runs alone must not install an old signed release with a known hole.
  rel=$(mktemp) || { finish failed "No temporary folder. Nothing was changed."; return; }
  if ! fetch "${RELEASES_URL:-https://api.github.com/repos/$BRIM_REPO/releases?per_page=10}" "$rel" 2> /dev/null; then
    rm -f "$rel"
    finish failed "GitHub did not answer with the list of releases. Nothing was changed. Try again in a few minutes."
    return
  fi
  newest=$(grep -o '"tag_name": *"[^"]*"' "$rel" | cut -d'"' -f4 | head -n 10)
  rm -f "$rel"
  # By digest: the registry cannot hand over anything but the approved bytes. The tags compose runs
  # move only after the backup, so a run that stops before it leaves every tag as it was.
  while read -r svc ref digest; do
    img="${ref%:*}@$digest"
    if ! out=$(timeout 900 docker pull -q "$img" 2>&1); then
      finish failed "Downloading the $svc image of the approved build failed, nothing was changed: $(echo "$out" | tail -c 300)"
      return
    fi
    got=$(rev "$img")
    [ "$got" = "$target" ] || { finish failed "The $svc image of the approved build says it is version ${got:-unknown}, not $(echo "$target" | cut -c1-7). Nothing was changed."; return; }
    # Only releases are installed: the Images workflow sets this label only for a release tag on main,
    # and the label is part of the signed digest. A build of main from before releases has none.
    ver=$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.version"}}' "$img" 2> /dev/null)
    printf '%s\n' "$ver" | grep -Eqx 'v[0-9]+\.[0-9]+\.[0-9]+' || { finish failed "The $svc image of build $(echo "$target" | cut -c1-7) is not a release. Only releases are installed. Nothing was changed."; return; }
    printf '%s\n' "$newest" | grep -qxF "$ver" || { finish failed "$ver is not one of the 10 newest releases, so it is not installed. Nothing was changed."; return; }
    # A dashboard from before approved builds queues runs this updater refuses, and one from before
    # the rename to Brim (no org.brim.update) checks only the old repository: installing either would
    # leave the Update button with no way forward.
    if [ "$svc" = dashboard ] && [ "$(docker image inspect -f '{{index .Config.Labels "org.brim.update"}}' "$img")" != digest ]; then
      finish failed "Build $(echo "$target" | cut -c1-7) is older than installing approved builds, so its Update page could not update again. Pick a newer build. Nothing was changed."
      return
    fi
  done < "$OLD"
  # The new updater, checked like the others. A run from a dashboard that does not name it installs
  # the rest, and this updater stays.
  uref=$(docker inspect -f '{{.Config.Image}}' "$(hostname)" 2> /dev/null)
  udigest=$(q -v id="$RUN" <<'SQL'
select coalesce(digests ->> 'updater', '') from update_runs where id = :id and digests ->> 'updater' ~ '^sha256:[0-9a-f]{64}$';
SQL
)
  if [ -n "$udigest" ] && [ -n "$uref" ]; then
    case $uref in *:latest) ;; *) finish failed "BRIM_TAG is set in .env on the server, so the updater runs a pinned version. Remove that line and run docker compose up -d, then update again. Nothing was changed."; return ;; esac
    why=$(attested "${uref%:*}" "$udigest") || { finish failed "The updater image of the approved build is not installed: $why. Nothing was changed."; return; }
    img="${uref%:*}@$udigest"
    out=$(timeout 900 docker pull -q "$img" 2>&1) || { finish failed "Downloading the updater image of the approved build failed, nothing was changed: $(echo "$out" | tail -c 300)"; return; }
    [ "$(rev "$img")" = "$target" ] || { finish failed "The updater image of the approved build says it is version $(rev "$img"), not $(echo "$target" | cut -c1-7). Nothing was changed."; return; }
    # A tag of its own, so the clean-up after the update does not remove it before the swap.
    docker tag "$img" "${uref%:*}:next" || { finish failed "Could not keep the new updater image. Nothing was changed."; return; }
  else
    udigest=
  fi
  # psql only fills :'vars' in stdin, never in -c.
  q -v id="$RUN" -v sha="$target" <<'SQL'
update update_runs set to_sha = :'sha' where id = :id;
SQL

  step 2
  # A rollback brings back only the old images, not the data a new migration changed or dropped.
  # Made here, after the checks that can end the run, so a run that changes nothing never rotates
  # out the dump from before a migration. The server's own pg_dump (a newer one writes settings an
  # older server refuses); -Z gzips the whole plain dump. timeout runs inside the container, so it
  # stops pg_dump itself, not only the exec client.
  grep -q ' /backups ' /proc/mounts || { finish failed "No backup folder is mounted: run scripts/verify-release.sh && docker compose up -d --pull never on the server, then update again."; return; }
  free=$(df -Pk /backups | awk 'NR == 2 { print $4 }')
  size=$(q -c "select pg_database_size(current_database()) / 1024")
  if [ -z "$free" ] || [ -z "$size" ] || [ "$free" -lt $((size * 2)) ]; then
    finish failed "Not enough free disk space for the database backup before the update (free: $((${free:-0} / 1024)) MB, needed: twice the database, $((${size:-0} * 2 / 1024)) MB). Nothing was changed."
    return
  fi
  # Encrypted to the backup key when it is set, like the daily copies (DEPLOY.md section 8): the dump holds
  # sessions and 2FA secrets. A key age refuses stops the update before anything changes.
  key=${BACKUP_AGE_RECIPIENT:-}
  if [ -n "$key" ] && ! age -r "$key" < /dev/null > /dev/null 2>&1; then
    finish failed "BACKUP_AGE_RECIPIENT in .env is not a valid age public key (age1...), so the database backup before the update cannot be encrypted. Nothing was changed."
    return
  fi
  dump=/backups/pre-update-$RUN.sql.gz
  if ! err=$( (umask 077; timeout 960 $DC exec -T postgres timeout 900 pg_dump --lock-wait-timeout=60s --clean --if-exists -Z 6 -U "$DB_USER" "$DB_NAME" > "$dump.tmp") 2>&1) || ! gunzip -t "$dump.tmp" 2> /dev/null; then
    rm -f "$dump.tmp"
    finish failed "The database backup before the update failed, nothing was changed: $(echo "${err:-the dump did not finish within 15 minutes or is not a complete gzip file}" | tail -c 300)"
    return
  fi
  if [ -n "$key" ]; then
    if ! (umask 077; age -r "$key" -o "$dump.age.tmp" "$dump.tmp"); then
      rm -f "$dump.tmp" "$dump.age.tmp"
      finish failed "Encrypting the database backup before the update failed, nothing was changed."
      return
    fi
    rm -f "$dump.tmp"
    mv "$dump.age.tmp" "$dump.age"
  else
    mv "$dump.tmp" "$dump"
  fi
  # Keep the newest three; prune_dumps also removes any older than 30 days.
  ls -1t /backups/pre-update-*.sql.gz* | tail -n +4 | xargs -r rm -f
  # The compose file and scripts of the release: the folder moves to the commit the signed images
  # name, and only then. Keys the new files need are made here; other images they pin come by digest.
  # Not in $( ): move_files sets MOVED, which the rollback needs.
  before=$(hashes)
  move_files "$target" > /tmp/moved 2>&1 || { finish failed "The server files were not updated: $(cat /tmp/moved). Nothing was changed."; return; }
  # The backup folders as host paths: the folder above the Brim folder is the owner's home.
  made=$(new_keys /project && write_folders) || { rollback "A new key could not be written to .env."; return; }
  [ -z "$made" ] || echo "made the new keys in .env: $(echo $made)"
  # Nothing unsigned runs: the services this run installs use the checked Brim images, and every other
  # service (in any profile) names its image by digest.
  checked=$(awk '{ print $2 }' "$OLD"; echo "${uref:-}")
  rest=$($DC --profile '*' config --services 2> /dev/null) || { rollback "The compose file of the release cannot be read with this .env."; return; }
  rest=$(printf '%s\n' "$rest" | grep -vxE 'bot|dashboard|mcp|updater|migrate')
  mine=$($DC config --images $SVCS migrate 2> /dev/null) || { rollback "The compose file of the release cannot be read with this .env."; return; }
  imgs=
  [ -z "$rest" ] || imgs=$($DC --profile '*' config --images $rest 2> /dev/null) || { rollback "The compose file of the release cannot be read with this .env."; return; }
  for ref in $mine; do
    printf '%s\n' "$checked" | grep -qxF "$ref" && continue
    rollback "The compose file of the release runs the image $ref, which is neither checked nor pinned by its digest."
    return
  done
  for ref in $imgs; do
    printf '%s\n' "$ref" | grep -Eq '@sha256:[0-9a-f]{64}$' && continue
    rollback "The compose file of the release names the image $ref, which is neither checked nor pinned by its digest."
    return
  done
  for ref in $(printf '%s\n' "$imgs" | grep '@sha256:'); do
    docker image inspect "$ref" > /dev/null 2>&1 && continue
    out=$(timeout 900 docker pull -q "$ref" 2>&1) || { rollback "Downloading $ref failed: $(echo "$out" | tail -c 300)"; return; }
  done
  CHANGED=$(changed "$before")
  if [ -n "$CHANGED" ]; then
    out=$(timeout 300 $DC up -d --no-deps --no-build --pull never --wait $CHANGED 2>&1) || { rollback "Starting the other services on the new compose file failed: $(echo "$out" | tail -c 300)"; return; }
  fi
  while read -r svc ref digest; do
    docker tag "${ref%:*}@$digest" "$ref" || { rollback "Could not tag the new $svc image."; return; }
  done < "$OLD"
  # --force-recreate: with a pinned tag the pull brings the same image, and the old container's
  # restart count would fail the health check.
  # The migrations and role passwords, as the superuser, before the new bot starts as brim_bot. Only
  # when the compose file has this step and the new bot image knows it: an older release's bot waits
  # for the schema as brim_bot (migrations stay additive), so it needs no step.
  bref=$(awk '$1 == "bot" { print $2 }' "$OLD")
  if $DC config --services 2> /dev/null | grep -qx migrate \
    && [ "$(docker image inspect -f '{{index .Config.Labels "org.brim.migrate"}}' "$bref" 2> /dev/null)" = 1 ]; then
    out=$(timeout 900 $DC run --rm --no-deps -T migrate 2>&1) || { rollback "Updating the database failed or took over 15 minutes: $(echo "$out" | tail -c 300)"; return; }
  fi
  out=$($DC up -d --no-deps --no-build --force-recreate bot 2>&1) || { rollback "Restarting the bot failed: $(echo "$out" | tail -c 300)"; return; }
  step 3
  out=$($DC up -d --no-deps --no-build --force-recreate dashboard 2>&1) || { rollback "Restarting the dashboard failed: $(echo "$out" | tail -c 300)"; return; }
  case " $SVCS " in *" mcp "*)
    out=$($DC up -d --no-deps --no-build --force-recreate mcp 2>&1) || { rollback "Restarting the MCP server failed: $(echo "$out" | tail -c 300)"; return; } ;;
  esac

  step 4
  settled || { rollback "The new version did not start properly."; return; }
  finish done ""
  old_volumes
  # Old images no longer named by a tag (the one before the rollback image, failed pulls) fill the disk.
  # Only images with Brim's revision label; the rollback image keeps its tag.
  docker image prune -f --filter label=org.opencontainers.image.revision > /dev/null 2>&1 || true
  # An image pulled by its digest keeps its name with the tag <none>, which prune does not count as unused.
  docker image ls --filter 'reference=ghcr.io/thomkr01/brim-*' --format '{{.Tag}} {{.ID}}' 2> /dev/null \
    | awk '$1 == "<none>" {print $2}' | sort -u | xargs docker rmi > /dev/null 2>&1 || true
  # Last: this container is made new, so nothing may follow.
  [ -z "$udigest" ] || swap_updater "$uref" "$udigest" "$target"
}

# The daily database backup: scripts/backup.sh of the Brim folder, once a day from BACKUP_HOUR (UTC), in
# the background, so the heartbeat goes on. An update waits for it (run), so no script moves under a
# running backup. The day of the last start is the mark .timer in the backup folder: backup.sh started
# in another way (an old cron line) does nothing while the mark is fresh. backup.sh notes each result
# in db_backup_status, which the Overview and the MCP status show. Off without BACKUP_DIR.
BPID= BRETRY= SWAPPING=
backup_end() {
  if wait "$BPID"; then
    echo "daily backup: done"
    BRETRY=
  else
    echo "daily backup failed: $(tail -n 1 /tmp/backup.log)"
    # Tried again 2 hours later, the same day.
    BRETRY=$(($(date +%s) + 7200))
  fi
  BPID=
  # The copies, the log and the mark stay the owner's, as when the backup ran from the owner's cron.
  find "$BACKUP_DIR" -maxdepth 1 \( -name '*.sql.gz*' -o -name restore-test.log -o -name .timer \) \
    -exec chown -h "$(stat -c '%u:%g' /project)" {} + 2> /dev/null || true
}
backup_tick() {
  if [ -n "$BPID" ]; then
    kill -0 "$BPID" 2> /dev/null || backup_end
    return 0
  fi
  [ -n "${BACKUP_DIR:-}" ] && [ -d "$BACKUP_DIR" ] && [ -f /project/scripts/backup.sh ] || return 0
  hour=${BACKUP_HOUR:-4}
  hour=${hour#0}
  case ${hour:-0} in [0-9] | 1[0-9] | 2[0-3]) hour=${hour:-0} ;; *) hour=4 ;; esac
  now=$(date -u +%H)
  now=${now#0}
  [ "${now:-0}" -ge "$hour" ] || return 0
  if [ "$(cat "$BACKUP_DIR/.timer" 2> /dev/null)" = "$(date -u +%F)" ]; then
    [ -n "$BRETRY" ] && [ "$(date +%s)" -ge "$BRETRY" ] || return 0
  fi
  BRETRY=
  date -u +%F > "$BACKUP_DIR/.timer"
  # A backup that hangs (a stalled upload) ends after 2 hours: an update waits for it.
  BACKUP_TIMER=1 timeout 7200 bash /project/scripts/backup.sh > /tmp/backup.log 2>&1 &
  BPID=$!
}

# A backup cut off by a restart of this container (its half file is left) runs again the same day.
backup_restarted() {
  [ -n "${BACKUP_DIR:-}" ] && [ -d "$BACKUP_DIR" ] || return 0
  [ -n "$(find "$BACKUP_DIR" -maxdepth 1 -name '*.tmp' 2> /dev/null)" ] || return 0
  find "$BACKUP_DIR" -maxdepth 1 -name '*.tmp' -delete
  rm -f "$BACKUP_DIR/.timer"
}

# Dumps from before an update are kept 30 days at most (PRIVACY.md).
prune_dumps() {
  find /backups -maxdepth 1 -name 'pre-update-*.sql.gz*' -mtime +30 -delete 2> /dev/null || true
}

# The bot runs the migrations and starts at the same time as this container: wait until the tables
# and columns this script uses exist, so its first writes do not fail on an older schema.
until q -c "select target_sha, digests from update_runs limit 0" > /dev/null 2>&1 \
  && q -c "select sha, sha_at from updater_seen limit 0" > /dev/null 2>&1; do
  sleep 3
done
# A run cut off by a restart of this container cannot be resumed safely.
q -c "update update_runs set status = 'failed', error = 'The updater restarted during the update. Check the server and try again.', finished_at = now() where status = 'running'"
backup_folders
backup_restarted
n=0
while :; do
  # The heartbeat carries this updater's commit: the dashboard warns when it lags behind.
  [ $((n % 1200)) -eq 0 ] && prune_dumps
  [ $((n % 10)) -eq 0 ] && q -v sha="${BRIM_SHA:-}" <<'SQL'
insert into updater_seen (id, at, sha, sha_at) values (true, now(), nullif(nullif(:'sha', ''), 'dev'), now())
on conflict (id) do update set at = now(), sha = excluded.sha, sha_at = now();
SQL
  # Runs are done one at a time inside this loop, so a row still 'running' here lost its last
  # write (the database was briefly unreachable); without this the dashboard would wait forever.
  [ $((n % 10)) -eq 0 ] && q -c "update update_runs set status = 'failed', error = 'The updater could not record the end of the update because the database did not answer. Check the server and try again.', finished_at = now() where status = 'running'"
  n=$((n + 1))
  # While a swap makes this container new, it starts no backup and no update.
  [ -n "$SWAPPING" ] && [ "$(date +%s)" -lt "$SWAPPING" ] && { sleep 3; continue; }
  backup_tick
  RUN=$(q -c "update update_runs set status = 'running' where id = (select min(id) from update_runs where status = 'queued') returning id" 2> /dev/null)
  [ -n "$RUN" ] && run
  sleep 3
done
