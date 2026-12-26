# A rename or a new part failed a test that was not run

When: You rename a label, button or route, or add a send with buttons or an MCP text.
Do: Search `tests/` for the old name in the same change. Run `cargo test -p brim previews` for buttons, `cargo test -p brim-mcp` for MCP texts.
Why: The filtered test run did not hold them.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests, web app.

## Cases

### A changed MCP tool description reached the AI model unseen.

AI clients take new tool text without asking the user, and nothing in CI compared it. *Avoid:* `crates/mcp/tests/definitions.rs` pins the instructions and every tool definition in `definitions.json`; a change fails CI until the reviewed file is updated with `UPDATE_DEFINITIONS=1`.

### A new send with buttons failed a test the filtered run did not touch.

`previews::every_send_with_buttons_is_known` scans the source for each message send with components and pins the count per file. A filtered test run of the changed module skips it. *Avoid:* a change that adds `.components(`, `components: Some(` or a send with buttons also runs `cargo test -p brim previews`, and pins the new count in `SENDS_WITH_BUTTONS` with a line that says what the send is.

### A page change left the browser test on the old page

Two changes in one landing changed what a page shows: Protection got its own switch in the sidebar, and the Giveaways messages lost the editor beside the preview for the shared Edit this message button. The browser test still had the old switch list and looked for the old editor, so the sweep failed only at the join. *Avoid:* when a change adds, removes or renames a thing on a page, search `tests/e2e` for the old thing in the same change, and run the sweep before the branch is called ready.

### A rename or a changed feature left the old name or list in the test.

The test waited for "Edit message" after the button got a new name (join launch-rework). It also kept a fixed module list with no Protection and looked for the old inline Giveaways editor (join v2.0.8). The feature was right; the test was old. *Avoid:* a rename of a label, button or route is searched in `tests/e2e` in the same change. A test that checks a list the dashboard draws reads the list from the page or from the same source as the dashboard, never a copy. *Check:* the work-branch sweep fails on the branch that made the change.

### A test row's level ignored what the call changes.

`deep.js` expected a Trusted Admin to roll back to History v1. v1 comes from `dashboard.js`, before `levels.sql` adds the TA and EO, so the rollback also changes both lists, and `api::rollback` needs an owner for the TA list and the Discord owner for Extra Owners (same rule as `put_permits`). The owner's rollback also wiped the TA, EO and permits for later phases. *Avoid:* a matrix row's level is the strictest rule the call touches with the fixture's data; a row that changes fixture data undoes it (the rollback row runs `levels.sql` again).

### Browser sweep faults that were first seen on the join (2026-12-10 to 2026-12-15)

The browser sweep (`e2e`) ran only on a `join/*` branch and a tag. Builders ran only the unit tests of the changed part, so each of these faults was first seen when all work was joined, and the join stopped. All of them would have shown on the work branch. *Avoid and check:* the sweep runs in CI on each push of a branch that, compared with main, changes what it tests (`SWEEP_PATHS` in `ci.yml`: the dashboard and the crates it is built from, `tests/e2e`, the workspace manifests), and the landing check (`land-check.sh`) refuses a join with such a commit when its work branch has no green `e2e` on its head. The causes:
