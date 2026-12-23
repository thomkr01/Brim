# The page was empty between a setup run and its result

At the end of a setup run the page was blank for a moment. The run and the result were two screens. The change took the whole old screen away in one step, and `motion::enter` started the new one at opacity 0. So the first frames after the change always hold nothing. How long that lasts depends on when the browser draws the first step of the fade: a few frames on a fast computer, longer when it is busy with a new picture, new icons and the answers of the saves.

*Avoid:* work that turns into its result is one view (`shown` in setup.rs): the picture, the headline and the buttons stay in the page and only their content changes. `motion::enter` is for a move to another place, on a press. A pose that changes keeps its `img` and changes `src`, so the old picture stays until the new one is loaded.

*Check:* the part "1-click" of `tests/e2e/setup.js` notes every frame from the run to the result. It fails on a frame with no text in view, on a fade and on a text that goes and comes back.
