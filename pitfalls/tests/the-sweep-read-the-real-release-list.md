# The browser sweep read the real release list

The Update page asked GitHub for the releases in the sweep too. Its rows came and went between runs of the same code, so a run passed once and failed the next time.

*Avoid:* a test asks no outside service. `BRIM_GITHUB_API` points the dashboard at the mock (`tests/e2e/mock_github.py`); it takes a `127.0.0.1` address only, so no server can be moved to another source of releases.

*Check:* the test `only_a_local_mock_replaces_github` in `crates/core/src/release.rs`.
