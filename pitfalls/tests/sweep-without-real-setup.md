# The branch sweep measured the pages before a real 1-click setup

The widths part on a work branch ran after `tests/e2e/setup.js`. That test answers the setup calls in the page and makes no channels or roles. Rows that only a real setup makes, such as the Information badge and the Compatibility check issues, were first measured in the nightly deep run, after main had moved.
*Avoid:* on the branch sweep, the extras part of `tests/e2e/deep.js` runs the real 1-click setup before the pages part and the widths part. A page state that only a real setup makes is measured on each branch.
*Check:* `tests/e2e/run.sh` runs the extras part before the pages and widths parts on the third dashboard, and the CI summary lists its FAIL lines.
