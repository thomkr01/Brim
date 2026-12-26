# A container lost a file, a right or a volume

When: You change a compose service: its user, volume, secret, `read_only`, hardening or image.
Do: Give each service `*hardening` and only the rights its entrypoint needs. A new user gets a new volume name. Test on a server folder that ran the old version. Read private files from inside the container. The updater starts only the services whose config changed.
Why: The new file was tried only on an empty machine.
Check: `tests/updater-images.sh` in CI job `check` for the images; none for rights and volumes.
Seen: CI and release.

## Cases

### A `git pull` in the old folder would start the bot on an empty database.

With `name: brim` in docker-compose.yml, a server set up before the rename (`~/tommybot`, project `tommybot`) that pulls the new file gets new, empty volumes `brim_*`: the bot would start in every server with no settings, permits or whitelist. The Update page also told such a server to run `git pull`. *Avoid:* the compose file needs `BRIM_NAMES=1` in `.env` (`x-names`), so the old folder refuses to start (`git checkout HEAD@{1}` goes back); the bot and the dashboard also stop at start under the old names, so no Update page runs there. The move itself copies the volume and renames database and roles in the copy, so the old volumes stay as the way back.

### A compose secret from `.env` cannot go into a `read_only` container.

Compose copies a secret with `environment:` into the container at start and refuses a read-only one ("`file` is the sole supported option"). A `file:` secret is a bind mount, which the updater cannot recreate: it runs compose with the project at `/project`, a path the host does not have. *Avoid:* the bot token is an `environment:` secret and the bot and dashboard are not `read_only` (they drop all capabilities instead). Try a compose change on a real Docker daemon (`dockerd` runs in the cloud container) before you write it into DEPLOY.md. A variable set in the shell wins over `.env`, also for secrets.

### A service that stops being root cannot write to its old volume.

The bot, the dashboard and the MCP server now run as uid 10001. The `logs` volume was made when they ran as root, so its folder belongs to root and the new user cannot write a log file there. Docker copies the owner from the image only into a new, empty volume. *Avoid:* when a service changes its user, give it a new volume name (`applogs`), whose folder the image makes and owns (`Dockerfile`, `base` stage), and tell the owner in DEPLOY.md to remove the old one. Try it on a real Docker daemon with the old volume in place.

### A test read a root-only file that passed only as root.

The updater writes its database dump as root with mode 600, as it must on a server. `tests/e2e/updater.sh` read the dump's first bytes from the host. Locally the test ran as root and passed; CI runs it as the runner user, so `head` got "Permission denied" and the test failed. Root cause: a test of a private file read it as the host user, so it depended on who ran it. *Avoid:* read a file a container keeps private from inside that container (`dc exec -T updater ...`), and check its owner and mode there too. Never loosen the mode for a test. Run a Docker test once as a plain user in the docker group before you push it.

### An update restarted Postgres in the middle of the run.

After the folder move, the updater ran `docker compose up` on every service it does not install itself. Compose v5 in the updater image recreates a container that compose v2 made, because the two store a different image label (the index digest against the image id). So Postgres and the other services were recreated during the update, and the updater's own database writes failed. The local updater test passed, because the host there had compose v5 too. *Avoid:* the updater compares `docker compose config --hash` of the other services before and after the move, by the files and `.env`, and starts only the services that changed; the rollback starts the same ones. Never decide "changed" from the running containers, which depend on the compose version that made them. *Check:* `tests/e2e/updater.sh` fails when the good update gives Postgres a new container. CI runs it with compose v2 on the host (pinned in the `e2e-updater` job), and the updater image has v5, so the version gap is always tested. The fault was first seen on a join, because `e2e-updater` ran only there: it now also runs on each work branch that changes the updater's files (`UPDATER_PATHS` in the `changes` job).

### The hardening block covered only the two services that hold the bot token.

`x-hardening` (`cap_drop: [ALL]`, `no-new-privileges`) was added to bot and dashboard only, so the MCP server, Postgres and the tunnel kept Docker's default capabilities. *Avoid:* every new service gets `*hardening`. Postgres needs `CHOWN, DAC_OVERRIDE, FOWNER, SETGID, SETUID` back for its entrypoint (without `DAC_OVERRIDE` it cannot read its own data folder at start). The updater gets only `no-new-privileges`: its Docker socket is root on the host anyway, and dropping capabilities could break the dump into a `./pre-update` owned by another user. A change to `docker-compose.yml` reaches the server only with the server command.

### The updater image was the whole Postgres image, and Postgres ran with 100-connection defaults.

The updater only needs `psql`: its image was 594 MB (amd64) instead of 183 MB. Postgres had `shared_buffers` 128 MB and `max_connections` 100 for a small database. *Avoid:* the updater copies `psql` and its libraries out of the pinned Postgres image onto plain Alpine of the same release (no package install; the `pgclient` stage in `Dockerfile`); a new `psql` library dependency shows as `not found` in `ldd /usr/local/bin/psql` inside the image, so check that after a Postgres image bump. `max_connections=40` in `docker-compose.yml` must stay above the worst case of all pools plus listeners (bot 10+2, dashboard 10+2, MCP 3, updater, dumps, admin about 33): add a new pool to the comment and the number when a service or a pool grows, or connections wait for the 30 s acquire timeout.
