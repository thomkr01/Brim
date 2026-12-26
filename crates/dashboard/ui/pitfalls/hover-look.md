# A hover changed the wrong look or moved a box

When: You add a hover, pressed, selected or focus look.
Do: List the `:hover` form of the selected rule. Hover is an outline or a colour, never a move. Rows use `--ol-hover` and `--ol-pick`. Set the label colour with the fill, and look at each state.
Why: A hover rule is stronger than it looks, and a moved box jumps under the pointer.
Check: `tools/ui-centring.mjs` in CI job `dashboard-ui` fails on a hover that moves a box; none for the other looks.
Seen: web app.

## Cases

### A hover rule beats the "selected" rule

`nav a:not(.srv):hover` has higher specificity than `nav a.on` (`:not(.srv)` counts as a class). The selected link got the dark hover background with dark text (1.1:1).
*Avoid:* a selected/active rule lists its `:hover` variant with the same selectors: `nav a.on, nav a.on:not(.srv):hover { ... }`. Check: the `contrast` phase of `tests/e2e/deep.js` hovers every link and button on every page in light and dark and fails under 3:1.

### A pressed button turned white under its label (front page)

The white layer of a pressed button (`::before`, `z-index:-1`) lay over the button's own fill, because the press transform makes the button a stacking context; light labels became white on white. Fixed by removing the layer. *Avoid:* a state that changes a button's fill sets the label colour with it. Look at the pressed, hover and focus still of every button style in both browsers before reporting.

### Animations always play; hover never lifts lines or scene pieces (front page)

Owner rule: animations are always on for the whole site; no motion switch, no saved choice, no rule that stops them, also under `prefers-reduced-motion`. `design/bundle.css` does not cut `tb-` animations; it only removes the 2 px hover lift.

The front page lifted on hover because the global `button:hover` rule (`style.css`) and `.card.link` moved the line buttons and scene pieces up. The shield outline looked thicker on one side because an inner shield cut with the same percent polygon is thinner on the slanted sides.

*Avoid:* on the front page a line only turns grey to white on hover; nothing moves (`.land .feat-tab`, `.land .scene` pieces). Check a hover rule written for all buttons on the front page. A shape outline is a stroke (mask), never a smaller copy of the shape.

### Each list drew its own hover and drag look (sortable list)

The saved messages list had an orange hover outline, Channel Setup a background only, Permits up and down buttons: three looks for one idea, and orange on hover said "selected" when nothing was. Native HTML drag does nothing on a touch screen, so a whole-row drag cannot be the phone way.

*Avoid:* a sortable or selectable row takes its outlines from `--ol-hover` (grey) and `--ol-pick` (orange) in `style.css`; a new sortable list uses `.slist` / `.srow` with `Grip` from `common.rs` (mouse: native drag on the row; finger: pointer events on the grip only). A confirm dialog opened from another dialog comes after it in the page, or it opens under it.

### Hover and focus lines come from the element's own geometry

A hover line, ring or highlight is a layer ON the element it marks, never a separate shape beside it.
- Wrong: a second box, mask or border next to the button with its own size and radius (drifts, gap or hairline, not concentric).
- Right: `position:relative` on the element and a `::before` with `inset:-<width>`, `border-radius:calc(<the element's radius> + <width>)`, `z-index:-1`. The element covers the middle, so the line is an even edge. Take the radius from the same token as the element.
- A hover line must not change layout: use `inset`, no border or margin.

Two causes of a clipped ring:
1. A parent with `overflow` (`main { overflow-x:clip }`, `nav { overflow:auto }`) cuts a ring drawn outside. Give the parent `overflow:visible` where safe, or draw the ring inside with a negative `outline-offset`.
2. `clip-path` on the element cuts its own `filter` glow (see "A glow and a clip-path on one element").

*Avoid:* after any change to a button, Tab through the page and check each focus ring is complete on all sides.

### Hover moves the box

Hover lifted or scaled buttons and cards, so they jumped under the pointer. Hover is the grey outline layer (`--ol-hover`) on the element's own box. `tools/ui-centring.mjs` catches it.
