# A test could not fail, or did not run

When: You write an "it did not happen" check, a skip, or a new test file or part.
Do: See it fail once. Give it a control that does act. A missing database is a failure in CI. Check that CI runs it.
Why: A green run says nothing about a test that never ran.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests.

## Cases

### A new test was joined before it ever ran.

The GitLab feed test clicked "Add feed" while the button was still off and waited 30 s (join gitlab-feed-parity); a Message Builder test waited for a mark that the change no longer drew (join community-forms-ui-login). *Avoid and check:* the work-branch sweep runs every new or changed test before the join; the landing check refuses the join without it.

### Faults that only the nightly deep run could find reached main

A read-only page with no note and text out of its card after a 1-click setup were first seen in the nightly deep run, after main had moved. The sweep on a work branch ran the write checks of every level, but not the parts that open every page as every level and at three window widths. These parts ran only at night.
*Avoid:* the sweep on a work branch runs the pages part and the widths part of `tests/e2e/deep.js` too, on a third dashboard with its own database, after a 1-click setup (`tests/e2e/setup.js`), at the same time as the other parts. A check that the night run has and the branch sweep has not is added to the branch sweep, or named here with the reason. Night only for now: the owner part (every owner control, about 17 minutes) and the contrast part (about 7 minutes), because together they would double the time of the branch sweep.
*Check:* `tests/e2e/run.sh` ends with the exit of the pages and widths parts; the CI summary lists their FAIL lines.

### Tests that could not fail.

A native AutoMod test never approved its rule, so every hit stopped before the whitelist it tested; two tests asserted only "nothing happened"; a core test checked a drifted copy of antinuke SQL; the OAuth test allowed a refresh to move `exp`; two tests shared `T::new(601)`; one ordered two handlers with a 100 ms sleep. *Avoid:* an "it did not act" assert has a control in the same test that does act; never test a copy of production SQL; assert the exact value of a security limit; each `T::new` number is unique; wait for the event (a mock call), not a fixed time.

### The dashboard access matrix ran only by hand, and a wrong refusal only made a note.

`deep.js`'s matrix ran with `DEEP=1` only, and a refused user who got 400/404/500 was a NOTE, so a route that validates before it checks access passed. *Avoid:* `run.sh` always runs `DEEP_ONLY=matrix`; a refused user must get 401 or 403, and a 5xx for an allowed user fails.

### The DB tests skipped green and ran on any database.

Without `DATABASE_URL` about 500 tests passed without running; with a production URL they deleted rows and changed the MCP role's password. *Avoid:* every DB test gets its URL from `db::test_url`: it panics in CI when the URL is missing, and refuses a database whose name does not end in `_test` unless `BRIM_TEST_DB=1` (CI sets it). `tests/e2e/run.sh` has the same check.

### The deep sweep ran nowhere, so its fails piled up

`tests/e2e/deep.js` takes about an hour, and no landing runs it in full: CI ran only its fast part (matrix, proofs, Fix all). The page, owner, extras, contrast and overflow parts ran only when someone started them by hand, so old fails were found all at once, months later, and mixed with test faults. Two of these were test faults: the overflow check counted the screen-reader text (`.sr`, clipped on purpose) as cut off, and it opened every row menu of Channel Setup at once, so the menus covered each other. *Avoid:* `ci.yml` runs the tests and all of `deep.js` every night on `main` (schedule). A red night stops no landing; the run's summary lists the FAIL lines, and each new fail is sorted by its cause the next day. *Check:* the nightly CI run on `main`.

### The layout shift check of the jump detector never ran.

In `jumps.js` the line that set the shift distance `d` was inside the comment of the line before, so every layout shift threw in the observer and no shift was ever reported. *Avoid:* a comment ends its line; code goes on the next line. *Check:* the route tab and switch row checks of `dashboard.js` run the detector.
