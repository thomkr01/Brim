# The web app crate was built or formatted like the rest

When: You check, format or build the web app crate.
Do: Run clippy for `wasm32-unknown-unknown` in `crates/dashboard/ui`. Format only your files with `rustfmt --edition 2021 <file>`. Use `trunk build --release` for pictures.
Why: The crate is outside the workspace and its files are not in the standard format.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### `cargo fmt` in the web app folder rewrote dozens of files.

The web app (`crates/dashboard/ui`) is outside the workspace (`members = ["crates/*"]` is one level deep), so CI's `cargo fmt --all --check` never reads it and most of its files are not in rustfmt shape. Running `cargo fmt` there changed 35 files that had nothing to do with the change. *Avoid:* in the web app, format only the files you wrote, with `rustfmt --edition 2021 <file>`; check `git status` before a commit lists only the files of the change.

### The debug wasm is about 100 MB

**The debug wasm is about 100 MB** and makes the page close silently in Playwright. *Avoid:* use `trunk build --release` for screenshots and the e2e sweep.

### The UI crate is not in the cargo workspace.

`cargo clippy` at the root does not check it. *Avoid:* run `cargo clippy --target wasm32-unknown-unknown -- -D warnings` in `crates/dashboard/ui`.
