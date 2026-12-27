# A browser test click landed on another part

When: You write a click in a browser test.
Do: Let Playwright check what lies under the pointer. Do not use `force: true`. In `tests/e2e/deep.js`, click a switch with `press`, which scrolls it to the middle of the window first.
Why: A forced click skips the check, so a sticky bar over the target catches the click with no error.
Check: `tools/e2e-lint.mjs` in CI job `dashboard-ui` fails on `force: true` without a reason on the line.
Seen: tests, web app.

## Cases

### A switch under the top bar did not change

The nightly deep sweep failed with "toggle gave no Unsaved changes bar" on Filters › Mentions and Filters › NSFW. The owner part scrolled through the number fields and stopped with the first switch at the top of the window, under the sticky top bar. Playwright does not scroll a part that is already in the window, and `force: true` skipped the check of what lies under the pointer, so the click hit the top bar. The switch kept its value, and no save bar came. A layout change moved the place where the scroll stopped, so other pages passed by chance.
*Avoid:* `press` in `tests/e2e/deep.js` scrolls the part to the middle, then clicks with the normal check. A click that another part catches is a named fail.
*Check:* `tools/e2e-lint.mjs` rule 8 fails `force: true`. The `owner` part of `tests/e2e/deep.js` clicks every first switch through `press`.
