# A new class name met an old rule

When: You choose a class name for a new part.
Do: Search `style.css` for the name first, and begin the name with that of the part.
Why: All rules are in one global file.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A new component class named `ring` took over the old score ring.

The chart ring of the statistics used `class="chart ring"`, and `.ring` already is the score ring in `style.css` (136 px, grid, animated), so the chart collapsed to a 150 px square. *Avoid:* `grep -n "\.name" crates/dashboard/ui/style.css` before a new class name, and prefix a component's classes with its own name (`donut-`, `chart-`).

### The drop line class `line` hit `.cs .line` (12 px top margin) and made the list jump on release.

The shared drag marked the row with the line using the class `line`. Channel Setup already has `.cs .line` for info paragraphs, so every row under the line sat 12 px lower while it showed and snapped back on release. *Avoid:* the drag uses `dropline`. Same rule as `ring`: search `style.css` for a class name before you use it on rows that sit in an old page, and step through a drop frame by frame (row tops before and after release must match).
