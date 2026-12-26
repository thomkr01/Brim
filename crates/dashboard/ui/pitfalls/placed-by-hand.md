# A part was moved into place by numbers

When: You want to move an icon, knob, cross or mark a little.
Do: Centre it by layout: a flex or grid box, centred on both axes. Never by an offset.
Why: A number fits one font and one screen.
Check: `tools/ui-centring.mjs` in CI job `dashboard-ui` for the classes and shapes it knows; none for a nudge of another class, a `::after` or an inline style.
Seen: web app.

## Cases

### Content placed by hand, not centred by layout

An icon, chip cross, switch knob or row item was moved by a `vertical-align` number, float, negative margin or absolute offset, so it sat low or off the middle. Make the box flex or grid with `align-items:center` and let the icon be a block; `vertical-align` takes only a keyword. `tools/ui-centring.mjs` catches it.
