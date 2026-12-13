# Build and test

[Back to the README](../README.md)

## Without Docker

You need a recent stable Rust toolchain and Postgres 16.

```sh
set -a;. ./.env; set +a       # the programs read the environment, not .env
cargo run --release -p brim

# in a second terminal: build the dashboard UI once, then run it
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
(cd crates/dashboard/ui && trunk build --release)
cargo run --release -p brim-dashboard
```

## Tests

```sh
cargo test --workspace
```

Set `DATABASE_URL` to include the database tests. They delete rows and change the database role of the AI connector. They refuse a database whose name does not end in `_test`, unless `BRIM_TEST_DB=1` is set. Never point them at a real database.

## Test without Discord credentials

`tests/e2e/run.sh` runs the workspace tests against a local Postgres. It starts the dashboard against `tests/e2e/mock_discord.py`, a fake Discord REST API. Headless Chromium logs in and opens every dashboard page. The run fails on console errors, HTTP 5xx answers or blank pages. Screenshots go to `/tmp/e2e`.

It needs postgresql-16, trunk, and Node with Playwright (`NODE_PATH` set to the global modules). The bot needs a real token, so the run does not cover gateway behaviour.

## Before you push

CI stops at the first check that fails. Run the fast ones first, as CI runs them:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

For a change to the dashboard's web app, run the same clippy in `crates/dashboard/ui` with `--target wasm32-unknown-unknown`. The browser test runs only on a `join/...` branch, a release tag and a manual run, so run `tests/e2e/run.sh` yourself when a change alters a dashboard page.

## Pitfalls

`MAP.md` shows where things are. `PITFALLS.md` lists the bugs that are fixed and why they happened.
