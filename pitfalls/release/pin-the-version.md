# A build took a version that nobody chose

When: You add an image, action, tool or dependency to CI, the Dockerfile or a compose file.
Do: Name an exact version at least two weeks old, an action by full commit SHA, a build with `--locked`. Postgres keeps its major tag, and a new major is planned work. Fix an advisory with `cargo update -p <crate>`.
Why: A moving tag changes the build with no commit.
Check: `tools/rust-check.mjs` in CI job `check` (Rust version), `tests/updater-images.sh` there (Alpine release of the updater), `scripts/check-vendor.sh` in the supply-chain job (vendored crate), `audit` job (advisories). The other pins have no check.
Seen: CI and release.

## Cases

### A new Rust arrived by itself and turned finished work red

The CI jobs installed `stable`, while the images used a fixed Rust. On the day of a new release, clippy failed on a line that no one had changed.

*Avoid:* `rust-toolchain.toml` names the one Rust version. Every CI job reads it, and the Dockerfile names the same one. Move both in one change, with the fixes the new version asks for.

*Check:* `node tools/rust-check.mjs` in CI job `check`.

### A new RustSec advisory turns the `audit` job red.

*Avoid:* fix with `cargo update -p <crate>`. A new dependency can also pull a crate back to an older, vulnerable version (tract 0.21 pinned `time` below 0.3.42): after adding a dependency, diff `Cargo.lock` for downgrades. Ignore an advisory in `.cargo/audit.toml` only with a reason, as for RUSTSEC-2023-0071 (rsa only via the unused sqlx-mysql).

### CI ran unpinned upstream code with the default token scope.

`pipx install graphifyy` and `npm i playwright` took the newest release on every run, and only `images.yml` set `permissions:`. *Avoid:* pin every installed tool to an exact version, and give each workflow `permissions: contents: read` (a job that pushes images asks for `packages: write` itself).

### Dependabot would offer a Postgres major upgrade.

The docker-compose ecosystem proposes the newest `postgres` tag, so a merged bump plus `docker compose up -d` starts Postgres 18 on the version-16 data volume, which refuses to start. *Avoid:* the docker-compose entry ignores `postgres` `version-update:semver-major`; a major upgrade is a planned pg_upgrade.

### GitHub Actions were pinned by tag.

A `uses:` tag (`@v7`, `@stable`) can be moved by its owner to other code; `images.yml` can push the images the updater installs. *Avoid:* `uses:` names a full commit SHA with the tag as a comment (Dependabot updates both). `dtolnay/rust-toolchain` then needs a `toolchain:` input, since it reads the toolchain from its ref name.

### Images were pulled by a moving tag.

`rust:1-bookworm`, `debian:bookworm-slim`, `docker:28-cli` and the backup script's `rclone/rclone` (`latest`) changed under the same name, so two builds or backups of one commit could run different code. *Avoid:* name an exact version that is at least two weeks old (`rclone/rclone:1.75.2`). Postgres keeps its major tag (`postgres:16`): an exact minor pin can be older than the one a server already runs, and the `-alpine` variant would change the collation library under the data volume. The rclone pin is moved by hand.

### The patched twilight-model was outside every check.

`vendor/twilight-model` is a path crate, so Cargo.lock has no checksum for it and cargo audit skips it; nothing showed whether its bytes were still the upstream release plus our one change. *Avoid:* `scripts/check-vendor.sh` (CI supply-chain job) rebuilds it from the crates.io release in `vendor/twilight-model.lock` plus `vendor/twilight-model.patch` and fails on any other difference, and CI runs `cargo audit -f vendor/twilight-model.lock`. On a twilight upgrade, update both files. A cargo audit that ran only when Cargo files changed, in its own workflow, did not stop an image either: it is a CI job, and Images publish only after CI passed.

### The UI build took new dependency versions without a commit.

The UI crate's `Cargo.lock` was gitignored and the Dockerfile ran `cargo generate-lockfile`, so a bad upstream patch release could change or break the dashboard. `cloudflared:latest` had the same problem. *Avoid:* `crates/dashboard/ui/Cargo.lock` is committed; the Dockerfile runs `cargo fetch --locked`, CI runs the UI checks `--locked`, and the release build is `--locked`. Third-party images in compose name a version. After a UI dependency change, commit the new lockfile.

### The updater and the image it copies from could move apart

`postgres:19-alpine` does not name its Alpine release, and a new digest of it moved to a newer Alpine while the updater stayed on the old one. The copied libraries then meet another C library. *Avoid:* the `pgclient` tag names the Alpine release (`postgres:19-alpine3.25`), and the `updater` stage uses the same one; move both together. *Check:* `tests/updater-images.sh`.

### Trunk's prebuilt wasm-bindgen needs a newer glibc.

On the arm64 VPS `trunk build` failed with `GLIBC_2.38 not found`. *Avoid:* the Dockerfile builds `wasm-bindgen-cli` itself at the version the UI lockfile resolves to. Don't hardcode the version: read it from the `wasm-bindgen` entry of `crates/dashboard/ui/Cargo.lock`, before the UI code is copied in, so the build cache keeps this step.
