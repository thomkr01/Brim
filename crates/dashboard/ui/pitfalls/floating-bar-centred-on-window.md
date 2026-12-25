# The push bar and the top message stood centred on the window

The "1 change not pushed yet" bar and the message at the top of a page were centred on the whole window. The side menu takes the left part of the window, so on a 1024 px screen the bar lay over the menu and hid a switch, and on a wide screen the message stood left of the page title.
*Avoid:* a fixed bar or message starts at `--content-left`, the left edge of the content beside the menu, and centres with `margin-inline:auto`. It never uses `left:50%` with a transform. `--content-left` comes from the menu width token `--nav-w` and is 0 where the menu is hidden.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a visible `.bar` or `.toast` whose centre is not the centre of `main`, also once with a pending change on Channel Setup.
