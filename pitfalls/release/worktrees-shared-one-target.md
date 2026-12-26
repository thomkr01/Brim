# Two checkouts shared one build folder or database

When: You build or test in more than one checkout at the same time.
Do: Give each its own `CARGO_TARGET_DIR` and database.
Why: The builds overwrite each other's files.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### Parallel worktrees shared one target and one DB.

Cargo mixed crates from different worktrees, one branch's migration broke the others' tests, and four targets (about 7 GB each) filled the disk. *Avoid:* one `CARGO_TARGET_DIR` and one database per worktree (`su postgres -c "createdb X"`; `createdb -h localhost` hangs on a password prompt). Delete finished targets.
