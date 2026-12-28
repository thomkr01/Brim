#!/usr/bin/env bash
# Runs the real updater image against a throwaway compose project and a local registry: one good
# update, one whose dashboard crashes and must be rolled back, and one that also breaks the old version
# (like a migration the old binary does not know), which must be reported as failed. The project folder
# is a git clone: an update moves it to the commit the images name, adds missing random keys to .env,
# removes listed old volumes, and puts a new updater in place of the old one. Needs Docker. Run from the repo root.
set -euo pipefail
reg=localhost:5555
dir=$(mktemp -d)
mkdir "$dir/m" "$dir/b" "$dir/att"
cat crates/core/migrations/1700_update_runs.sql crates/core/migrations/4014_update_target.sql > "$dir/schema.sql"
docker build -q --target updater -t brim-updater:test . > /dev/null
docker run -d --rm --name updtest-registry -p 5555:5000 registry:2 > /dev/null
dc() { docker compose --project-directory "$dir" "$@"; }
# Each clean-up step may find its part gone already (set -e holds inside the trap too).
trap 'dc down -v -t 1 > /dev/null 2>&1; docker rm -f updtest-registry brim-updater-swap > /dev/null 2>&1 || true; docker volume rm updtest_oldvol > /dev/null 2>&1 || true; rm -rf "$dir"' EXIT

# push <service> <sha> <cmd>: publishes a tiny image standing in for a Brim release ($VER, v1.0.0
# by default, is its version label) and keeps its
# registry digest in $dir/<service>.digest (what the dashboard approves). It is tagged under
# 127.0.0.1 so the local build does not take the tag of the image compose runs, as CI never would.
push() {
  # The service label keeps the bot and mcp images apart: with the same bytes they share one digest, and
  # so one record, on an engine that builds without BuildKit.
  printf 'FROM busybox:1.36\nLABEL org.opencontainers.image.revision=%s org.opencontainers.image.version=%s %s=%s test.service=%s org.brim.migrate=1\nCMD ["sh", "-c", "%s"]\n' "$2" "${VER:-v1.0.0}" "${LABEL:-org.brim.update}" "${4:-digest}" "$1" "$3" \
    | docker build -q -t "127.0.0.1:5555/$1:latest" - > /dev/null
  docker push -q "127.0.0.1:5555/$1:latest" > /dev/null
  docker inspect -f '{{index .RepoDigests 0}}' "127.0.0.1:5555/$1:latest" | sed 's/.*@//' > "$dir/$1.digest"
  attest "$1"
}
# attest <service>: GitHub's signed build record for the last pushed digest, as the stub GitHub serves it
# (the list GitHub gives, one line, with the statement in the bundle as the Images workflow writes it).
# $REPO: the repository the record names (Brim by default). $SIG: what the stand-in gh finds in the
# record's signature (good by default).
attest() {
  d=$(cat "$dir/$1.digest")
  st=$(printf '{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"%s/%s","digest":{"sha256":"%s"}}],"predicateType":"https://slsa.dev/provenance/v1","predicate":{"buildDefinition":{"externalParameters":{"workflow":{"ref":"refs/heads/main","repository":"%s","path":".github/workflows/images.yml"}}}}}' "$reg" "$1" "${d#sha256:}" "${REPO:-https://github.com/thomkr01/Brim}" | base64 -w0)
  printf '{"attestations":[{"repository_id":1,"bundle_url":"","initiator":"user","bundle":{"dsseEnvelope":{"payload":"%s"},"sigtest":"%s"}}]}' "$st" "${SIG:-good}" > "$dir/att/$d"
}
# push_updater <sha> [entrypoint]: the updater under test as the release <sha> (its heartbeat names it),
# in the registry with its record, digest in $dir/updater.digest. An entrypoint makes a broken one.
push_updater() {
  { printf 'FROM brim-updater:test\nLABEL org.opencontainers.image.revision=%s org.opencontainers.image.version=v1.0.0\nENV BRIM_SHA=%s\n' "$1" "$1"
    [ -z "${2:-}" ] || printf 'ENTRYPOINT ["sh", "-c", "%s"]\n' "$2"; } | docker build -q -t "127.0.0.1:5555/updater:latest" - > /dev/null
  docker push -q "127.0.0.1:5555/updater:latest" > /dev/null
  docker inspect -f '{{index .RepoDigests 0}}' "127.0.0.1:5555/updater:latest" | sed 's/.*@//' > "$dir/updater.digest"
  attest updater
}
seen() { sql "select coalesce(sha, '') from updater_seen"; }
# The stand-in for gh in the updater: real Sigstore signatures cannot be made here (tests/verify/run.sh
# checks a real one). It must be called with the repository, the signer workflow and the ref, and it
# accepts a record whose signature is marked good.
cat > "$dir/gh" <<'SH'
#!/bin/sh
case "$*" in
  "attestation verify "*"--repo thomkr01/Brim"*"--signer-workflow thomkr01/Brim/.github/workflows/images.yml"*"--source-ref refs/heads/main"*) ;;
  *) echo "gh called with the wrong arguments: $*" >&2; exit 2 ;;
esac
while [ $# -gt 0 ]; do [ "$1" = --bundle ] && b=$2; shift; done
grep -q '"sigtest":"good"' "$b" || { echo "signature is not valid" >&2; exit 1; }
SH
chmod +x "$dir/gh"
# The marker in /m stands in for a newer migration: a version that finds it does not start.
serve='[ ! -e /m/new ] || exit 1; mkdir -p /w && echo ok > /w/index.html && exec httpd -f -p 8080 -h /w'
# The project folder is a git clone, as on a server. sha <letter>: a commit of release <letter>, its
# file release.txt says the letter. The same letter gives the same commit.
git -C "$dir" init -q
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z
sha() {
  [ -f "$dir/.git/sha-$1" ] && { cat "$dir/.git/sha-$1"; return; }
  idx=$(mktemp)
  GIT_INDEX_FILE=$idx git -C "$dir" read-tree "$(cat "$dir/.git/base")"
  blob=$(echo "$1" | git -C "$dir" hash-object -w --stdin)
  GIT_INDEX_FILE=$idx git -C "$dir" update-index --add --cacheinfo "100644,$blob,release.txt"
  # Release u adds a service whose image is neither checked nor pinned (in a profile, so it never starts).
  if [ "$1" = u ]; then
    c=$({ git -C "$dir" cat-file blob "$(cat "$dir/.git/base"):docker-compose.yml" | sed '/^volumes:$/,$d'; printf '  extra: { image: "busybox:1.36", profiles: [never] }\nvolumes:\n  keepvol:\n'; } | git -C "$dir" hash-object -w --stdin)
    GIT_INDEX_FILE=$idx git -C "$dir" update-index --cacheinfo "100644,$c,docker-compose.yml"
  fi
  tree=$(GIT_INDEX_FILE=$idx git -C "$dir" write-tree)
  rm -f "$idx"
  git -C "$dir" commit-tree "$tree" -p "$(cat "$dir/.git/base")" -m "release $1" | tee "$dir/.git/sha-$1"
}
head_is() { [ "$(git -C "$dir" rev-parse HEAD)" = "$(sha "$1")" ] && [ "$(cat "$dir/release.txt")" = "$1" ]; }

cat > "$dir/docker-compose.yml" <<YML
name: updtest
services:
  postgres:
    image: postgres:16-alpine@sha256:38fc304aa5b136f221507ef048367b45c83eb46f171b72bb944de128966a79d6
    environment: { POSTGRES_PASSWORD: x }
    healthcheck: { test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "postgres"], interval: 1s, retries: 30 }
  # The dependencies of docker-compose.yml: bot, dashboard and mcp wait for migrate, which waits for
  # Postgres. A check that reads a service's images with its dependencies then sees Postgres too.
  bot: { image: "$reg/bot:latest", restart: unless-stopped, volumes: ["keepvol:/k"], depends_on: { migrate: { condition: service_completed_successfully } } }
  mcp: { image: "$reg/mcp:latest", restart: unless-stopped, depends_on: { migrate: { condition: service_completed_successfully } } }
  dashboard: { image: "$reg/dashboard:latest", restart: unless-stopped, volumes: ["$dir/m:/m"], depends_on: { migrate: { condition: service_completed_successfully } } }
  # The one-shot migration step, run by the updater before it restarts the bot: it notes each run.
  migrate: { image: "$reg/bot:latest", command: ["sh", "-c", "echo ran >> /m/migrated"], restart: "no", volumes: ["$dir/m:/m"], depends_on: { postgres: { condition: service_healthy } } }
  # Stands in for GitHub's attestation API.
  attest: { image: "busybox:1.36@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662", command: ["httpd", "-f", "-p", "8080", "-h", "/att"], volumes: ["$dir/att:/att:ro"] }
  updater:
    image: "$reg/updater:latest"
    depends_on: { postgres: { condition: service_healthy } }
    # Shorter health waits than on a server: these stand-in images start at once.
    # RELEASES_URL: GitHub's release list, served by the same stand-in. The backup key is a public key only.
    environment: { DATABASE_URL: "postgres://postgres:x@postgres:5432/postgres", ATTEST_URL: "http://attest:8080", RELEASES_URL: "http://attest:8080/releases", GIT_URL: /nowhere.git, SWAP_SECS: 20, BACKUP_DIR: "$dir/bk", BACKUP_HOUR: "0", BACKUP_AGE_RECIPIENT: "age1qfars8v2fxd508y4mjg8u83uyseauxp3lmhw3jmlflzcm6uqa9gqkknyat", SETTLE_TRIES: 10, SETTLE_SECS: 5 }
    volumes: ["/var/run/docker.sock:/var/run/docker.sock", ".:/project", "$dir/b:/backups", "$dir/gh:/usr/local/bin/gh:ro", "$dir/bk:$dir/bk"]
volumes:
  keepvol:
YML
# The first commit holds the compose file and the lists; every release commit builds on it.
mkdir -p "$dir/scripts"
printf 'TEST_KEY\nKEPT_KEY\n' > "$dir/scripts/random-keys.txt"
printf 'updtest_oldvol\nupdtest_keepvol\n' > "$dir/scripts/old-volumes.txt"
# Stands in for the daily database backup: notes that the updater's timer started it.
printf '#!/usr/bin/env bash\n[ -n "${BACKUP_TIMER:-}" ] && echo ran > "$BACKUP_DIR/ran"\n' > "$dir/scripts/backup.sh"
mkdir -p "$dir/bk"
echo base > "$dir/release.txt"
git -C "$dir" add docker-compose.yml scripts release.txt
git -C "$dir" commit -qm base
git -C "$dir" rev-parse HEAD > "$dir/.git/base"
git -C "$dir" checkout -q --detach "$(sha a)"
printf 'KEPT_KEY=keep-me\nTEST_KEY=\nBACKUP_DIR=%s/bk\nRCLONE_CONFIG_DIR=%s/rc\n' "$dir" "$dir" > "$dir/.env"
docker volume create updtest_oldvol > /dev/null

sql() { dc exec -T postgres psql -U postgres -Atqc "$1"; }
label() { docker inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$(dc ps -q "${1:-dashboard}")"; }
# update <sha> [bot digest]: queues a run for that build (the last pushed digests, as the dashboard
# would) and prints "status|to_sha|steps" once the updater has finished it.
update() {
  # WITH_UPDATER=1: the dashboard also names the new updater image.
  u=; [ -z "${WITH_UPDATER:-}" ] || u=", 'updater', '$(cat "$dir/updater.digest")'"
  sql "insert into update_runs (requested_by, target_sha, digests) values (1, '$1',
    jsonb_build_object('bot', '${2:-$(cat "$dir/bot.digest")}', 'dashboard', '$(cat "$dir/dashboard.digest")', 'mcp', '$(cat "$dir/mcp.digest")'$u))"
  update_wait
}
update_wait() {
  for _ in $(seq 240); do
    r=$(sql "select status, to_sha, cardinality(step_times) from update_runs order by id desc limit 1")
    case $r in queued* | running*) sleep 1 ;; *) echo "$r"; return ;; esac
  done
  echo timeout
}
fail() { echo "FAIL: $*"; dc logs updater | tail -20; exit 1; }
# The newest releases as GitHub lists them: the test images are v1.0.0.
printf '[{"tag_name":"v1.0.1"},{"tag_name": "v1.0.0"}]' > "$dir/att/releases"

push bot "$(sha a)" 'exec sleep 3600'
push mcp "$(sha a)" 'exec sleep 3600'
push dashboard "$(sha a)" "$serve"
push_updater "$(sha a)"
# --pull always: a local tag left by an earlier run would start the wrong version.
dc up -d --wait --pull always postgres bot dashboard mcp attest > /dev/null 2>&1
# The first start ran migrate for the dependencies; the checks below count the updater's runs only.
rm -f "$dir/m/migrated"
# The updater starts before the migrations, as on a deploy where the bot migrates as it starts.
# A dump that a restart cut off: the updater removes it when it starts.
mkdir -p "$dir/b" && echo half > "$dir/b/pre-update-0.sql.gz.tmp"
dc up -d --pull always updater > /dev/null 2>&1
sleep 5
dc exec -T postgres psql -U postgres -q < "$dir/schema.sql"
for _ in $(seq 30); do [ -n "$(sql 'select at from updater_seen')" ] && break; sleep 1; done
[ -n "$(sql 'select at from updater_seen')" ] || fail "no heartbeat"
[ ! -e "$dir/b/pre-update-0.sql.gz.tmp" ] || fail "a half dump from before the start was kept"
dc logs updater 2>&1 | grep ERROR > /dev/null && fail "the updater wrote before the migrations ran"

# The daily backup: the timer starts backup.sh once that day, the files stay the folder owner's, and
# a start in another way (an old cron line) does nothing while the timer's mark is fresh.
for _ in $(seq 30); do [ -f "$dir/bk/ran" ] && break; sleep 1; done
[ -f "$dir/bk/ran" ] || fail "the timer did not start the daily backup"
[ "$(cat "$dir/bk/.timer")" = "$(date -u +%F)" ] || fail "the timer did not mark the day"
for _ in $(seq 10); do [ "$(stat -c %u "$dir/bk/.timer")" = "$(id -u)" ] && break; sleep 1; done
[ "$(stat -c %u "$dir/bk/.timer")" = "$(id -u)" ] || fail "the backup mark is not the folder owner's"
rm "$dir/bk/ran"
BACKUP_DIR=$dir/bk "$(dirname "$0")/../../scripts/backup.sh" > "$dir/cron.out" 2>&1 || fail "a cron start failed beside the timer: $(cat "$dir/cron.out")"
[ ! -s "$dir/cron.out" ] || fail "a cron start beside the timer printed: $(cat "$dir/cron.out")"
sleep 6
[ ! -f "$dir/bk/ran" ] || fail "the timer started the backup twice on one day"
# The backup folders are written into .env as host paths when missing, and a set one is kept.
mkdir -p "$dir/hp/home"
printf 'BACKUP_DIR=/kept\n' > "$dir/hp/.env"
docker run --rm -v "$dir/hp:/hp" --entrypoint sh "$reg/updater:latest" -c '. /usr/local/lib/env-keys.sh && host_paths /hp /hp/home' > /dev/null \
  || fail "host_paths failed"
grep -qx 'BACKUP_DIR=/kept' "$dir/hp/.env" || fail "a set BACKUP_DIR was changed"
grep -qx 'RCLONE_CONFIG_DIR=/hp/home/.config/rclone' "$dir/hp/.env" || fail "RCLONE_CONFIG_DIR was not written"
printf 'RCLONE_CONFIG_DIR="/q"\n' >> "$dir/hp/.env"
[ "$(docker run --rm -v "$dir/hp:/hp" --entrypoint sh "$reg/updater:latest" -c '. /usr/local/lib/env-keys.sh && env_get /hp RCLONE_CONFIG_DIR')" = /q ] \
  || fail "a quoted value is read with its quotes"
echo "ok: daily backup timer"

# Refused, nothing pulled: a run with no approved build (an older dashboard), and a digest whose
# image is another version than the approved one.
sql "insert into update_runs (requested_by) values (1)"
r=$(update_wait)
case $r in failed*) ;; *) fail "run without an approved build: $r" ;; esac
a_bot=$(cat "$dir/bot.digest")
push bot "$(sha b)" 'exec sleep 3600'
push mcp "$(sha b)" 'exec sleep 3600'
push dashboard "$(sha b)" "$serve"
r=$(update "$(sha b)" "$a_bot")
case $r in failed*) ;; *) fail "digest of another version: $r" ;; esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a refused run: $(label) $(sql "select error from update_runs order by id desc limit 1")"
# A digest with no signed build record (a row written straight into the database) is refused.
rm "$dir/att/$(cat "$dir/bot.digest")"
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "digest without a signed build record: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"signed build record"*) ;; *) fail "missing build record not explained" ;;
esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a run without a build record"

# A record whose Sigstore signature is not valid is refused although GitHub lists it, nothing changed.
SIG=bad attest bot
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "record with a bad signature: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"signature of the build record is not valid"*) ;; *) fail "bad signature not explained" ;;
esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a record with a bad signature"
attest bot

# A record from another repository (the old one too) is refused.
REPO=https://github.com/thomkr01/TommyBot attest bot
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "record from the old repository: $r" ;; esac
REPO=https://github.com/thomkr01/other attest bot
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "record from another repository: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"signed build record"*) ;; *) fail "record from another repository not explained" ;;
esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a record from another repository"
echo "ok: runs without the approved build refused"

# A dashboard build from before the rename to Brim (only the old label): refused, nothing changed.
attest bot
LABEL=org.tommybot.update push dashboard "$(sha b)" "$serve"
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "dashboard with only the old label: $r" ;; esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a build with only the old label"
echo "ok: dashboard build from before the rename refused"

# A build of main from before releases (no release version label) is refused, nothing changed.
attest bot
VER=none push dashboard "$(sha b)" "$serve"
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "build that is not a release: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"not a release"*) ;; *) fail "build that is not a release not explained" ;;
esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by a build that is not a release"
echo "ok: build that is not a release refused"

# A signed release that is not one of the 10 newest (an old one with a known hole) is refused.
VER=v0.9.0 push bot "$(sha b)" 'exec sleep 3600'
VER=v0.9.0 push mcp "$(sha b)" 'exec sleep 3600'
VER=v0.9.0 push dashboard "$(sha b)" "$serve"
r=$(update "$(sha b)")
case $r in failed*) ;; *) fail "release that is not one of the newest 10: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"not one of the 10 newest releases"*) ;; *) fail "old release not explained" ;;
esac
[ "$(label)" = "$(sha a)" ] || fail "dashboard changed by an old release"
echo "ok: old release refused"

# The good update: records name Brim, the dashboard carries only the new label.
push bot "$(sha b)" 'exec sleep 3600'
push mcp "$(sha b)" 'exec sleep 3600'
push dashboard "$(sha b)" "$serve"
pg=$(dc ps -q postgres)
r=$(update "$(sha b)")
[ "$r" = "done|$(sha b)|5" ] || fail "good update: $r"
# The compose file did not change for Postgres, so it keeps running (also when another compose version made it).
[ "$(dc ps -q postgres)" = "$pg" ] || fail "Postgres was recreated by an update that did not change it"
[ "$(label)" = "$(sha b)" ] || fail "dashboard not on the new image"
[ "$(label mcp)" = "$(sha b)" ] || fail "mcp not on the new image"
# The dump is encrypted to the backup key, and no plain copy is left.
d=$(ls "$dir"/b/pre-update-*.sql.gz.age 2> /dev/null | sed -n 1p)
[ -n "$d" ] || fail "no encrypted database dump before the good update"
# Read inside the updater: the dump is root's with mode 600, as on a server, and CI runs this test as
# another user. The mode is part of the check.
[ "$(dc exec -T updater stat -c '%u %a' "/backups/${d##*/}")" = "0 600" ] || fail "the dump is not private to root"
dc exec -T updater head -c 21 "/backups/${d##*/}" | grep 'age-encryption.org/v1' > /dev/null || fail "the dump is not an age file"
ls "$dir"/b/pre-update-*.sql.gz > /dev/null 2>&1 && fail "a plain dump was left"
[ -s "$dir/m/migrated" ] || fail "the migration step did not run before the bot restarted"
head_is b || fail "the folder is not on the release's commit"
[ "$(stat -c %u "$dir/.git/HEAD")" = "$(id -u)" ] || fail "git files left to root"
grep -Eqx 'TEST_KEY=[0-9a-f]{64}' "$dir/.env" || fail "the missing random key was not made"
grep -qx 'KEPT_KEY=keep-me' "$dir/.env" || fail "a key with a value was changed"
[ "$(grep -c '^TEST_KEY=' "$dir/.env")" = 1 ] || fail "the empty key line was kept"
key=$(grep '^TEST_KEY=' "$dir/.env")
docker volume inspect updtest_oldvol > /dev/null 2>&1 && fail "the listed old volume was not removed"
docker volume inspect updtest_keepvol > /dev/null 2>&1 || fail "a volume the compose file mounts was removed"
echo "ok: good update"


# A dashboard from before approved builds could never update again: refused.
push bot "$(sha e)" 'exec sleep 3600'
push mcp "$(sha e)" 'exec sleep 3600'
push dashboard "$(sha e)" "$serve" none
r=$(update "$(sha e)")
case $r in failed*) ;; *) fail "build without approved-build support: $r" ;; esac
[ "$(label)" = "$(sha b)" ] || fail "dashboard changed by a refused old build"
echo "ok: old dashboard build refused"

# A stopped MCP server stays stopped.
dc stop mcp > /dev/null 2>&1
push bot "$(sha f)" 'exec sleep 3600'
push mcp "$(sha f)" 'exec sleep 3600'
push dashboard "$(sha f)" "$serve"
r=$(update "$(sha f)")
[ "$r" = "done|$(sha f)|5" ] || fail "update with mcp stopped: $r"
[ -z "$(dc ps -q mcp)" ] || fail "a stopped mcp was started"
echo "ok: stopped mcp left alone"

push bot "$(sha c)" 'exec sleep 3600'
push mcp "$(sha c)" 'exec sleep 3600'
push dashboard "$(sha c)" 'exit 1'
r=$(update "$(sha c)")
case $r in rolled_back*) ;; *) fail "bad update: $r" ;; esac
[ "$(label)" = "$(sha f)" ] || fail "dashboard not rolled back"
head_is f || fail "the folder was not rolled back"
[ "$(docker inspect -f '{{.State.Running}}' "$(dc ps -q dashboard)")" = true ] || fail "dashboard down after rollback"
echo "ok: crashing update rolled back"

push bot "$(sha d)" 'exec sleep 3600'
push mcp "$(sha d)" 'exec sleep 3600'
push dashboard "$(sha d)" 'touch /m/new; exit 1'
r=$(update "$(sha d)")
case $r in failed*) ;; *) fail "update that breaks the old version: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"does not start either"*) ;; *) fail "failed rollback not explained" ;;
esac
echo "ok: rollback that does not start reported as failed"

# A file of the folder changed by hand: refused, nothing changed. (The old version starts again first.)
rm -f "$dir/m/new"
before=$(label)
echo changed > "$dir/release.txt"
push bot "$(sha g)" 'exec sleep 3600'
push mcp "$(sha g)" 'exec sleep 3600'
push dashboard "$(sha g)" "$serve"
r=$(update "$(sha g)")
case $r in failed*) ;; *) fail "folder changed by hand: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"changed by hand"*) ;; *) fail "hand change not explained" ;;
esac
[ "$(label)" = "$before" ] || fail "dashboard changed by a run on a folder changed by hand"
[ "$(git -C "$dir" rev-parse HEAD)" = "$(sha f)" ] || fail "folder moved on a folder changed by hand"
git -C "$dir" checkout -q release.txt
echo "ok: folder changed by hand refused"

# A release whose compose file names an image that is neither checked nor pinned: rolled back.
push bot "$(sha u)" 'exec sleep 3600'
push mcp "$(sha u)" 'exec sleep 3600'
push dashboard "$(sha u)" "$serve"
r=$(update "$(sha u)")
case $r in rolled_back*) ;; *) fail "release with an unpinned image: $r" ;; esac
case $(sql "select error from update_runs order by id desc limit 1") in
  *"neither checked nor pinned"*) ;; *) fail "unpinned image not explained" ;;
esac
head_is f || fail "the folder was not rolled back after an unpinned image"
echo "ok: release with an unpinned image refused"

# The new updater: one with a bad signature changes nothing; a good one takes the old one's place; one
# that sends no heartbeat is replaced by the old one again.
push bot "$(sha g)" 'exec sleep 3600'
push mcp "$(sha g)" 'exec sleep 3600'
push dashboard "$(sha g)" "$serve"
push_updater "$(sha g)"
SIG=bad attest updater
r=$(WITH_UPDATER=1 update "$(sha g)")
case $r in failed*) ;; *) fail "updater with a bad signature: $r" ;; esac
[ "$(label)" = "$before" ] && head_is f || fail "something changed by an updater with a bad signature"
attest updater
r=$(WITH_UPDATER=1 update "$(sha g)")
[ "$r" = "done|$(sha g)|5" ] || fail "update with a new updater: $r"
for _ in $(seq 60); do [ "$(seen)" = "$(sha g)" ] && break; sleep 1; done
[ "$(seen)" = "$(sha g)" ] || fail "the new updater did not take over: $(docker logs brim-updater-swap 2>&1 | tail -3)"
[ "$(label updater)" = "$(sha g)" ] || fail "the updater container is not the new one"
grep -qx "$key" "$dir/.env" || fail "a made key changed on the next update"
push bot "$(sha h)" 'exec sleep 3600'
push mcp "$(sha h)" 'exec sleep 3600'
push dashboard "$(sha h)" "$serve"
push_updater "$(sha h)" 'exec sleep 3600'
r=$(WITH_UPDATER=1 update "$(sha h)")
[ "$r" = "done|$(sha h)|5" ] || fail "update with a broken updater: $r"
sleep 25
# The updater container is made new in this time: no container for a moment.
for _ in $(seq 60); do [ "$(label updater 2> /dev/null)" = "$(sha g)" ] && [ "$(seen)" = "$(sha g)" ] && break; sleep 1; done
[ "$(label updater)" = "$(sha g)" ] || fail "the broken updater was not replaced by the old one: $(docker logs brim-updater-swap 2>&1 | tail -3)"
docker logs brim-updater-swap 2>&1 | grep "old updater runs again" > /dev/null || fail "the swap did not say it put the old updater back"
echo "ok: new updater checked, swapped in, and a broken one replaced by the old one"

sql "insert into update_runs (requested_by) values (1), (1)" 2> /dev/null && fail "two runs queued at once"
echo PASS
