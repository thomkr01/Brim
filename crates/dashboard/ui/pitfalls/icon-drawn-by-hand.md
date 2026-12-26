# An icon was copied, sized or coloured on its own

When: You draw an icon, a mark or a sign.
Do: Use `icons::icon`; it numbers the ids. The size goes on the box (`.i`), and the drawing fills it. On a filled button it takes the text colour.
Why: Copies share ids, and a size on the drawing leaves its box.
Check: `tools/ui-sizes.mjs` in CI job `dashboard-ui` fails on a size on the drawing; none for the colour.
Seen: web app.

## Cases

### Icon drawn outside its box

A style rule gave the svg of an icon a fixed size, and not its box (`.i`). The box kept its own size from the font, so the drawing spilled out of it and stood off-centre. It happened first with the info mark on Channel Setup and again with the source icon and the ⋮ of a Feeds row.
*Avoid:* the box has the size. Set width and height on `.i` (or on the element that holds it), and let `.i svg` fill it at 100%. Never set a width or height on an svg selector.
*Check:* `tools/ui-sizes.mjs` refuses a style rule that sets a width or height on an svg other than 100% (only the QR code is exempt, as it is no icon). The `overflow` part of `tests/e2e/deep.js` reports an icon drawn outside its box on any page.

### Icons on coloured buttons lost their contrast

Emoji pictures have an orange gradient (`fill="url(#name-grad)"`, `stroke` the same); the dashboard draws the same SVG through `icon`, so green Load, red Delete (backup page) and the wizard's green and red arrows showed orange on green and red. *Avoid:* on a filled button an icon takes the button's text colour. `style.css` sets `fill` and `stroke` to `currentColor` for the gradient parts under `button.go`, `button.danger`, `a.btn` (not ghost) and `.wiz .nav`, as the active menu link does. A new filled button style with an icon joins that list.

### Many copies of one SVG icon share its ids

Icons in `assets/icons` have fixed ids (`info-grad`, `info-cut`). With many copies on a page, all paint with the first copy's gradient and mask, and draw nothing once it is hidden (Chrome does not render a gradient from a `display:none` SVG). A first fix (`icon_unique` for the info icon only) left arrows, check rows and sidebar icons sharing ids: uniqueness was opt-in.
*Avoid:* `icons::icon` numbers the ids of every copy; it is the only way `icon` works. Never inline an `assets/icons` SVG another way (`include_str!` into `inner_html`) without the same numbering.

### The info mark on Channel Setup stood lower than the name

The shared rule gave the drawing of an info mark a fixed 20 px, and each smaller mark had to give its drawing the smaller size again. The Channel Setup rows made the mark's box 16 px but left the drawing at 20 px, so it hung out of its box downwards and stood lower than the name beside it.
*Avoid:* a mark's size is set on its box (`.tip .i`) only. The drawing always fills its box (`.tip svg` at 100 %), so no place sets the drawing's size.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports an icon drawn outside its box, on every page.

### The row menus of categories and channels did not stand in one line

A category row uses the caption size, and the ⋮ button took its size from the row. Its box was narrower than on a channel row, so the ⋮ of a category stood a little to the side of the ⋮ under it.
*Avoid:* a control that repeats on every row has its own size (`.rowmenu summary` uses `--fs-ui`) and does not take it from the row.
*Check:* look at Channel Setup with categories and channels after a 1-click setup; the ⋮ buttons stand in one column.
