# A long server name broke the button beside it

In the top bar on a phone, a long server name took the room of "Close setup", whose text then stood on two lines.

*Avoid:* in the header every child keeps its size (`header > * { flex:none }`), and only the text that may give way shrinks, with dots at its end (`min-width:0`, `text-overflow:ellipsis`). No width in pixels.

*Check:* "phone" in `tests/e2e/setup.js` opens the setup with a long server name.
