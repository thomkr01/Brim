# A browser test read or clicked before the page was ready

When: You write a browser test step: a read, a count, a click or a fill.
Do: Call `settle()` after each step, or wait with `until`, `shows` or `gone` for the exact thing that the next line needs. Make windows with `context()`.
Why: A fixed wait or a broader sign is too early on a slow runner.
Check: `tools/e2e-lint.mjs` in CI job `dashboard-ui` fails on it.
Seen: tests, web app.

## Cases

### A check could read the page before its data arrived, or after a step the lint did not know.

`settle` waited for fonts, frames and animations, not for open requests, and the lint knew only a fixed list of steps: a `fill`, a `focus`, a `dispatchEvent` or a database seed did not count, so four checks after a `fill` read a list at once. *Avoid:* make every window with `context()` from `tests/e2e/settle.js`; it counts the open fetch and XMLHttpRequest calls, and `settle` waits until none is open (same 5 s cap). *Check:* `tools/e2e-lint.mjs` fails `newContext()` outside `settle.js`, and counts every awaited call that is not on its list of reads and waits (`QUIET`) as a step; a helper whose body starts with `settle(` counts as a wait.

### A check read a page that was still loading between two requests

The nightly deep sweep failed once with "none overview: hidden but content shown", while the screenshot showed "No access". The page gate shows a skeleton until the access, the config and the list limits are loaded. Between two of these requests, no request was open and nothing moved, so `settle` saw a still page and the check read the skeleton. The cause was in the shared wait, so every check after `settle` could see a page that was not done.
*Avoid:* `settle` (`tests/e2e/settle.js`) also waits while a loading sign shows in `main`: the skeleton `.skel` or the loading dots `.working`. A page shows that it loads only with these two, the loading sign of the design rules (`<Working />` or a `.skel` block), never with a sign of its own, so `settle` knows every loading state.
*Check:* the `pages` part of `tests/e2e/deep.js` for the level with no access, every night on `main`, and every browser sweep, because each check reads after `settle`.

### A fixed wait was put back as settle() where the page works on a timer or loads a new page.

When the fixed waits of `dashboard.js` became `settle()`, two checks failed: the captcha preview redraws after a short timer, which `settle()` does not wait for, and "Log out everywhere" loads a new page, which ended the page that `settle()` read. The deep sweep then showed the same kind on the overview, tickets and verification pages: the dashboard starts glides and redraws with short `setTimeout` timers, and `settle()` returned before they ran. *Avoid:* `settle()` also waits for every timer of up to 1 s that has not run yet (counted in the window that `context()` makes); a result that comes later or from the server is read again with `until()`; `settle()` starts again on the new page when a step loads one. *Check:* the sweep fails such a check; break the page side of a changed check once to see that it still goes red.

### A key was pressed before the app had started.

`putback.js` failed once with "a new order shows no save bar". Between the load of the page and the start of the app no request was open and no loading sign showed, so `settle` ended. The key then went to a permit row that was still hidden, and a hidden row takes no focus. *Avoid:* `settle` also waits until the app has started (`body[data-up]`). *Check:* `settle` in `tests/e2e/settle.js`, used by every browser test.

### A lint that knows only some reads leaves holes.

The lint looked only at a check line right after a step, so a value read into a variable and checked later, a text or value read, an `evaluate` read, an absence check before the page was drawn and a fixed wait all went through. *Avoid:* in a finished test file every read comes after `settle()` since the last step, or inside `until()` or `waitForFunction()`; `gone()` comes after `settle()`; there is no fixed wait. In-page code that changes the page counts as a step. *Check:* `tools/e2e-lint.mjs` applies these rules to each file in `STRICT`; a file goes into `STRICT` when it passes them.

### A temp voice test counted the panel post before the panel was posted (2026-12-01)

`wait_for` waits for the channel row and the move, but the panel is posted after the move. A test that asserted at once that the panel was posted failed in CI on one run and passed on the next, and a test that took a count of posts as its baseline could count the panel as the new post. *Avoid:* wait for the post itself (`wait_for_panel`) before you assert or count in the temporary voice tests.

### A test checked that a part was there right after a click.

`embeds: list shows no Sent icon` counted the icons at once after the click on Back and failed the v2.0.8 tag: the list was not drawn yet. Sixty-eight more checks read `count()` or an `is...()` state the same way. *Avoid:* after a click, a key, a navigation or a size change, a check that a part is there or gone waits with a time limit: `shows(locator)`, `gone(locator)`, or `until(read, ok)` for a count or a state (`tests/e2e/settle.js`). *Check:* `tools/e2e-lint.mjs` fails a check line that reads `count()`, `isVisible()`, `isHidden()`, `isChecked()`, `isDisabled()`, `isEnabled()` or `isEditable()` after a step with no wait between.

### A test left a page before its requests were sent

"setup: leaving with a change" failed now and then with "the page reads score, and the test has no answer for it". The setup closed to the Overview, and the test opened the setup again as soon as the setup was gone. On a slow runner the Overview sent its request after that, so the test took it for a request of the setup. *Avoid:* call `settle()` on the page that a step opens before the next `goto`, also when the test reads nothing there. *Check:* the same part of `tests/e2e/setup.js`.

### A test read the page while a part still moved.

The tab line check read the line during its 0.25 s slide after a window size change (join v2.0.8). Fixed waits (`waitForTimeout(300)`) had the same fault on a slow runner in eleven more places. *Avoid:* after a window size change, a click, a key, a drag or a navigation, a read of a place, a size or a style comes after `await settle(page)` (`tests/e2e/settle.js`: fonts loaded, two frames, every animation with an end ended). *Check:* `tools/e2e-lint.mjs` (CI job `dashboard-ui`, and the start of `run.sh`) fails such a read with no `settle` or `waitForFunction` between. A read that must see the part move carries `e2e-lint: <reason>` on its line.

### An e2e step that fills a form right after `goto` can lose the fill.

The page rebuilds its inputs when its data arrives, so the user ID was empty when Add note was pressed and `POST /notes` answered 400 ("user ID must be a number"); it failed on some PRs only. *Avoid:* wait for `networkidle` after `goto` before filling, as for the dropdown pick above.

### An e2e step waited for a dropdown, not its options.

The Logging Cancel check waited for the channel select, which shows only "none" until the channel list loads. *Avoid:* wait for the option the step will pick (`option:nth-child(2)`).

### An e2e step waited for any row, not the one it made.

The notes check waited for "a note is listed", which old notes already met; the reload then swapped the card under the fill, so Save sent the old text. *Avoid:* wait for the exact value the step created.

### The branch sweep measured the pages before a real 1-click setup

The widths part on a work branch ran after `tests/e2e/setup.js`. That test answers the setup calls in the page and makes no channels or roles. Rows that only a real setup makes, such as the Information badge and the Compatibility check issues, were first measured in the nightly deep run, after main had moved.
*Avoid:* on the branch sweep, the extras part of `tests/e2e/deep.js` runs the real 1-click setup before the pages part and the widths part. A page state that only a real setup makes is measured on each branch.
*Check:* `tests/e2e/run.sh` runs the extras part before the pages and widths parts on the third dashboard, and the CI summary lists its FAIL lines.

### The e2e sweep read the sidebar links before they rendered.

`dashboard.js` waited for more than 10 `#/` links of any kind; the header's links met that before the sidebar's module links existed, so `links[0]` was undefined. *Avoid:* wait for the exact element the next line reads (here a `#/<id>/module/` link), never a count of something broader or a fixed sleep.

### The log setup step of the browser test read the config while a switch still saved it

The module switch saves in the background, and the test then read the config version and called the log setup with it. On a slow runner the switch's save came after the read, so the setup got 409 "config changed" and the test failed. *Avoid:* a test step that sends `expected_version` right after a save it did not wait for reads the version again and tries again on 409 (a few times, with a short wait).

### The release browser test waited for a page the leave guard held

`tests/e2e/dashboard.js` edited the Verification page, then `page.goto` to Messages: only a hash change, so `guard::hold` put the address back and asked "Unsaved changes"; "Add new message" timed out. The e2e job runs only on a tag, so main stayed green. *Avoid:* a step in `dashboard.js` that leaves an edited page goes through the shared `page.goto` wrapper, which answers "Discard changes". A new page guard needs no test change; a page that keeps edits on purpose is tested with its own click.

### The tab line check read the line while it moved

The card placement check sets the window to 390, 1400 and 2560 px on each settings page and then reads the tab line. A size change makes the line slide to its new place for 0.25 s (`.tabs::after` has a transition on `left`). The check read the line during the slide, so it found the line 265 to 300 px from its text on six pages, while the line was right. *Avoid:* a test that reads a moving part waits two frames and then for the part's own animations to end (`document.getAnimations()`), never a fixed wait. `lineOff` in `tests/e2e/dashboard.js` does this for every caller.
