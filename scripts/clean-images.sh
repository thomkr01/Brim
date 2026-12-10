#!/bin/sh
# Removes the old Brim images that an update leaves on the disk. Run it after `docker compose up`.
#
# An image pulled by its digest keeps its repository name and has the tag <none>. `docker image prune`
# does not count it as unused, so every update left four images behind. This script removes those
# images, and only those of Brim (ghcr.io/thomkr01/brim-* and the old tommybot-* names). An image a
# container uses is refused by Docker and stays. Tagged images stay: the running tag, `:rollback`, and
# every image of other software on the server.
# Show what it would remove, without removing: scripts/clean-images.sh --list
set -u
list=$(docker image ls --filter 'reference=ghcr.io/thomkr01/brim-*' --filter 'reference=ghcr.io/thomkr01/tommybot-*' \
  --format '{{.Repository}} {{.Tag}} {{.ID}} {{.Size}}' | awk '$2 == "<none>"')
[ -n "$list" ] || { echo "No old Brim images to remove."; exit 0; }
if [ "${1:-}" = "--list" ]; then
  printf '%s\n' "$list"
  exit 0
fi
printf '%s\n' "$list" | awk '{print $3}' | sort -u | xargs docker rmi > /dev/null 2>&1 || true
echo "Removed the old Brim images that no container uses."
