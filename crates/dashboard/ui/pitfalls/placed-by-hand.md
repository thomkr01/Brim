# A part was moved into place by numbers

When: You want to move an icon, knob, cross or mark a little.
Do: Centre it by layout: a flex or grid box, centred on both axes. Never by an offset.
Why: A number fits one font and one screen.
Check: `tools/ui-centring.mjs` in CI job `dashboard-ui`: a `vertical-align` number, a float, a nudge in `::before` or `::after` on any element, and a fixed position in an inline style.
Seen: web app.

## Cases

### Content placed by hand, not centred by layout

An icon, chip cross, switch knob or row item was moved by a `vertical-align` number, float, negative margin or absolute offset, so it sat low or off the middle. Make the box flex or grid with `align-items:center` and let the icon be a block; `vertical-align` takes only a keyword. `tools/ui-centring.mjs` catches it.

### The centring check knew only some classes

`tools/ui-centring.mjs` read a `vertical-align` number or a float only on a list of known classes, skipped every `::after` and did not read inline styles. A `vertical-align:-3px` on `.badge` passed. A line break in a list card (`::after`) cancelled the row gap with `margin:-4px` and passed too.
*Avoid:* a rule of the check holds for its whole kind, not for a list of classes. A line break in a flex row takes its space from the row gap and its own height, never from a negative margin.
*Check:* the check fails on `vertical-align:-3px` on `.badge`, a float on any class, a nudge in `::after` and `style="vertical-align:-3px"` in the page code. Only a picture that the text flows around (`.pose-side`) may float.

### The label text sat above the middle on the server's own pages

The verify page uses the font of the device. Its line has more room below the letters than above them, so even padding put "Brim" too high in its label. The titles have spaced letters, and the space after the last letter put them left of the middle. The check read only the web app.
*Avoid:* a label or button ends its box at the letters (`text-box:trim-both cap alphabetic`). Spaced letters get the same space on the left.
*Check:* the check now reads each `<style>` in `crates/dashboard/src`, and spaced letters in the web app too.
