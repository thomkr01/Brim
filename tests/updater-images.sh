#!/usr/bin/env bash
# The updater's image check (own_images and images_ok in scripts/env-keys.sh) on the real compose files:
# this branch's docker-compose.yml and the one of the newest release, the file an update moves away from.
# The check once read `config --images bot`, which also lists the images the bot depends on (Postgres
# through migrate), and refused every update. Needs the docker compose CLI only, no Docker daemon.
# Run from the repo root: tests/updater-images.sh
set -euo pipefail
. scripts/env-keys.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

# The updater copies psql and its libraries out of the Postgres image, so both use one Alpine release.
pg=$(sed -n 's/^FROM postgres:[0-9]*-alpine\([0-9.]*\)@.* AS pgclient$/\1/p' Dockerfile)
up=$(sed -n 's/^FROM alpine:\([0-9.]*\)@.* AS updater$/\1/p' Dockerfile)
[ -n "$pg" ] && [ "$pg" = "$up" ] || fail "Dockerfile: the pgclient image is on Alpine '$pg', the updater on '$up'"

# The newest release tag; a shallow CI checkout has no tags yet.
[ -n "$(git tag -l 'v*')" ] || git fetch -q --depth=1 origin '+refs/tags/v*:refs/tags/v*'
last=$(git tag -l 'v*' --sort=-v:refname | sed -n 1p)
[ -n "$last" ] || fail "no release tag found"
git show "$last:docker-compose.yml" > "$work/last.yml"
cp docker-compose.yml "$work/this.yml"

# The updater never reads a service's images with `config --images SERVICE` (it adds the dependencies).
! grep -n 'config --images' scripts/updater.sh || fail "scripts/updater.sh reads images with config --images: use own_images"

for name in this last; do
  dir=$work/$name && mkdir -p "$dir" && mv "$work/$name.yml" "$dir/docker-compose.yml"
  # Every variable the file requires, with a stand-in value.
  { echo BRIM_NAMES=1; grep -oE '\$\{[A-Z_]+:\?' "$dir/docker-compose.yml" | tr -d '${:?' | sort -u | sed 's/$/=x/' || true; } > "$dir/.env"
  dc=(docker compose --project-directory "$dir" -f "$dir/docker-compose.yml")
  map=$(own_images "${dc[@]}") || fail "$name: the compose file cannot be read"
  # One line per service, and Postgres only on its own line.
  [ "$(printf '%s\n' "$map" | wc -l)" = "$("${dc[@]}" --profile '*' config --services | wc -l)" ] || fail "$name: not one image per service: $map"
  [ "$(printf '%s\n' "$map" | grep -c ' postgres:')" = 1 ] || fail "$name: postgres is not one service's image"
  checked=$(printf '%s\n' "$map" | awk '$1 ~ /^(bot|dashboard|mcp|updater|migrate)$/ { print $2 }')
  why=$(printf '%s\n' "$map" | images_ok "bot dashboard mcp migrate" "$checked") || fail "$name: an update would stop: $why"
  # Still refused: a Brim service on an image that was not checked, and another service with no digest.
  bad=$(printf '%s\n' "$map" | sed 's|^bot .*|bot evil/bot@sha256:0000000000000000000000000000000000000000000000000000000000000000|')
  printf '%s\n' "$bad" | images_ok "bot dashboard mcp migrate" "$checked" > /dev/null && fail "$name: an unchecked bot image passed"
  bad=$(printf '%s\n' "$map" | sed 's|^postgres \([^@]*\)@.*|postgres \1|')
  printf '%s\n' "$bad" | images_ok "bot dashboard mcp migrate" "$checked" > /dev/null && fail "$name: an image with no digest passed"
  # Proof that the file still shows the fault the check once had: the bot's images include Postgres.
  "${dc[@]}" config --images bot | grep '^postgres:' > /dev/null || fail "$name: the bot no longer depends on Postgres; this test no longer covers the old fault"
  # Empty input or a missing Brim service is refused, not passed.
  printf '' | images_ok "bot dashboard" "$checked" > /dev/null && fail "$name: no images passed"
  printf '%s\n' "$map" | grep -v '^bot ' | images_ok "bot dashboard" "$checked" > /dev/null && fail "$name: a missing bot passed"
  echo "ok: $name ($( [ $name = last ] && echo "$last" || echo "this branch"))"
done
