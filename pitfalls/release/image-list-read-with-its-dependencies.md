# The updater read more images than the service's own

When: Code reads the image of one service from the compose files.
Do: Read it from the rendered file (`own_images` in `scripts/env-keys.sh`).
Why: `config --images <service>` also names what the service depends on.
Check: `tests/updater-images.sh` in CI job `check`.
Seen: CI and release.

## Cases

### The updater refused every release because of the services the bot depends on

The first update by button (v2.0.9 to v2.0.10) rolled back with "runs the image postgres:16-trixie@sha256:..., which is neither checked nor pinned by its digest". The updater checks that bot, dashboard, mcp and migrate run only the signed Brim images. It read their images with `docker compose config --images bot dashboard migrate`, but that command also prints the images of the services they depend on: bot and dashboard wait for migrate, and migrate waits for Postgres. So Postgres was counted as a Brim service, and every release was refused. The updater test did not see it, because its own small compose file had no `depends_on`. The check runs in the updater that is on the server, so a release cannot fix it by button: the server needs the fixed updater by hand once.

*Avoid:* read a service's own image from the rendered file (`own_images` in `scripts/env-keys.sh`), never with `config --images SERVICE`, and run a one-off service with `--no-deps`. A test compose file keeps the `depends_on` of `docker-compose.yml`.

*Check:* `tests/updater-images.sh` (CI job `check`) runs the check on this branch's `docker-compose.yml` and on the newest release's, with no Docker daemon. `tests/e2e/updater.sh` has the real dependency chain and fails on the old check.
