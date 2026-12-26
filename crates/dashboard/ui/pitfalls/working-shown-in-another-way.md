# A wait had no sign, or a sign of its own

When: An action or load takes more than a moment.
Do: Show the shared `Working` part, also after a page change. A bar or timer goes on with the page's own clock between answers.
Why: Each page drew its own wait.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A loading message blinked instead of using `Working`.

The Update page's queued note had no moving indicator. *Avoid:* a loading message or status line uses the shared `Working` component; only an item that is itself loading (placeholder bar, running step) may pulse, through the one `.skel, .checks li.run` rule in `style.css`.

### Auto Setup lost its "running" line.

The simpler Auto Setup page dropped the `<Working />` line, so a one-minute run showed nothing until the result. *Avoid:* every action that can take more than a few seconds shows the shared `Working` indicator while it runs.

### Loading dots blinked or froze with system animations off.

`.working` swapped the glide for an opacity pulse under reduced motion. *Avoid:* `Working` keeps its normal movement under reduced motion; only that component is exempt from the global reduced-motion rule.

### Loading looked different on every page

Pages showed "Loading...", a button box with dots, or nothing while a slow action ran. Owner rule: the dots and fun word indicator is the one loading indicator.

*Avoid:* every loading or working state uses `<Working />` from `common.rs`: four dots and a fun word, no box (a button that shows it drops its box), the word changes every 4 s, the dots glide slowly. No spinner, "Loading..." text or other indicator. Under reduced motion the dots pulse in place, so the global reduced-motion rule must not stop them.

### The Update page's time left and bar only moved with the server answers.

Both were worked out from the server's whole-second step time once per poll, so a slow answer froze them and the native `<progress>` jumped. *Avoid:* a running timer counts on from the last answer with the page's own clock (250 ms tick) and the bar is a `.pbar` with a 1 s linear width transition.
