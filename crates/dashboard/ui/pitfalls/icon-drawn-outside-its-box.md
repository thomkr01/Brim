# Icon drawn outside its box

A style rule gave the svg of an icon a fixed size, and not its box (`.i`). The box kept its own size from the font, so the drawing spilled out of it and stood off-centre. It happened first with the info mark on Channel Setup and again with the source icon and the ⋮ of a Feeds row.
*Avoid:* the box has the size. Set width and height on `.i` (or on the element that holds it), and let `.i svg` fill it at 100%. Never set a width or height on an svg selector.
*Check:* `tools/ui-sizes.mjs` refuses a style rule that sets a width or height on an svg other than 100% (only the QR code is exempt, as it is no icon). The `overflow` part of `tests/e2e/deep.js` reports an icon drawn outside its box on any page.
