# A wizard step kept the scroll, fold or focus of the step before

When: One view shows several screens after each other.
Do: React to the change in one place: scroll to the top, close folds, set the focus, and use `motion::enter`. Work that turns into its result stays one view.
Why: The browser holds these and not the page.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A wizard step opened in the middle of the page and changed with a blink

The wizard changes screens in place. The window kept its scroll place, so on a phone the next step opened below its heading, and nothing showed that the screen had changed.

*Avoid:* one place reacts to a screen change: scroll to the top, close what the browser holds open and move the screen in with `motion::enter`.

*Check:* the browser sweep part "Setup wizard" opens Advanced, scrolls down, presses Next and finds the page at its top with the fold closed.

### An opened Advanced part stayed open on the next wizard step

The wizard's steps reuse the same elements. The browser keeps `open` on a `<details>`, so the next step showed Advanced unfolded.

*Avoid:* when one view shows several screens, reset what the browser itself holds (`open`, scroll, focus) on a screen change.

*Check:* the browser sweep part "Setup wizard" opens Advanced, goes to the next step and finds it folded.

### The page was empty between a setup run and its result

At the end of a setup run the page was blank for a moment. The run and the result were two screens. The change took the whole old screen away in one step, and `motion::enter` started the new one at opacity 0. So the first frames after the change always hold nothing. How long that lasts depends on when the browser draws the first step of the fade: a few frames on a fast computer, longer when it is busy with a new picture, new icons and the answers of the saves.

*Avoid:* work that turns into its result is one view (`shown` in setup.rs): the picture, the headline and the buttons stay in the page and only their content changes. `motion::enter` is for a move to another place, on a press. A pose that changes keeps its `img` and changes `src`, so the old picture stays until the new one is loaded.

*Check:* the part "1-click" of `tests/e2e/setup.js` notes every frame from the run to the result. It fails on a frame with no text in view, on a fade and on a text that goes and comes back.
