# An opened Advanced part stayed open on the next wizard step

The wizard's steps reuse the same elements. The browser keeps `open` on a `<details>`, so the next step showed Advanced unfolded.

*Avoid:* when one view shows several screens, reset what the browser itself holds (`open`, scroll, focus) on a screen change.

*Check:* the browser sweep part "Setup wizard" opens Advanced, goes to the next step and finds it folded.
