# A test ran an old build or a file was missing from it

When: You run a test after a new migration or a page change.
Do: Run `touch crates/core/src/db.rs` after a new migration when the build is not clean. Let `run.sh` build the web app.
Why: The build did not see the new file.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests.

## Cases

### A new migration was missing from the test binary.

`sqlx::migrate!` embeds `crates/core/migrations` at compile time, and core had no build script, so after adding a migration an incremental build kept the old list and the tests ran without it. *Avoid:* `crates/core/build.rs` reruns on a change in `migrations`.

### New migration not in the e2e build.

`sqlx::migrate!` embeds the folder at compile time and core has no build script, so an incremental build after adding a migration ran without it ("relation does not exist"). *Avoid:* touch `crates/core/src/db.rs` after adding a migration locally; CI builds clean.

### The local e2e run used a web app built before the page change under test.

`tests/e2e/run.sh` built the web app only when `crates/dashboard/ui/dist/index.html` did not exist, so an old build stayed in use and the new page parts were missing (the colour picker check found no `button.cfield`). *Avoid:* `run.sh` now builds the web app again when any file in `crates/dashboard/ui/src`, its `index.html` or its `Cargo.toml` is newer than the built `index.html`. Never copy or reuse a `dist` folder from another head.
