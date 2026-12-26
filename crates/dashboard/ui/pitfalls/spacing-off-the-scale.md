# Spacing was off the 4 px scale

When: You set a margin, padding or gap.
Do: Use a multiple of 4 px or a `--space-N` token. A label beside its field outside a `.row` gets the class `field`.
Why: Sizes were typed by eye.
Check: `tools/ui-sizes.mjs` in CI job `dashboard-ui` fails on it.
Seen: web app.

## Cases

### A label with its field beside it outside a `.row`

**A label with its field beside it outside a `.row`** needs the `field` class, or the text touches the input.

### Spacing was off the 4 px grid in 233 places.

Tokens such as `space-6`, `space-10`, `space-18` and raw 2, 3, 6, 10 or 14 px values were used for margin, padding and gap. *Avoid:* every spacing is 4 px or a multiple of 4 (see `design/README.md`); `tools/ui-sizes.mjs` fails on a spacing off the grid, in `style.css` and `bundle.css`. A border or ring width uses `--stroke-2`, not a space token. A control whose inner offset changes (the toggle knob: track 44x24, knob 16 at 4 px) gets its size changed with it. Not covered by the lint: `em` spacing and positions set from Rust (`left`, `top` of popovers).
