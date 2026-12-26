# A control was written by hand although a shared part exists

When: You add a button, dialog, close cross, picker, drag, tab row, header, menu or colour box.
Do: Find the page that already has it and use its part from `common.rs`, `form.rs` or `colorpick.rs`. If it is local there, move it to the shared file first.
Why: The copy gets no later fixes.
Check: `tools/ui-sizes.mjs` and `tools/ui-centring.mjs` in CI job `dashboard-ui` for headers, tabs, add buttons, pickers, row menus, colour boxes, folds and close crosses; none for other parts.
Seen: web app.

## Cases

### A colour picked in more than one way

Two colour boxes used the system dialog and the embed editor had its own popup, and the premade colour was written four times. Every colour box is `ColorField`; the field hands in its premade colour from the one place that defines it (`EMBED_COLOUR`, the schema default). `tools/ui-sizes.mjs` fails on a `type="color"` input.

### A copy of a shared part: The saved message categories got their own copy of the Default messages group opener

**The saved message categories got their own copy of the Default messages group opener** (same markup and classes, plus a grip and labeled pill buttons), so the owner saw a new design for a job that already had one. *Avoid:* before a new row, opener, list or button, find the page that already does the job and use its component; if it is a local closure there, move it to `common.rs` first (as `HubRow`) and use it on both pages. Extra controls on a shared part stay as quiet as the page's existing ones (icon buttons with a title, like the message row actions). A list that reuses another page's look takes all of it: same left edge, same indent (`.hubsubs`), nothing added beside the rows (no grip column, no line of buttons under the open row); extra controls go inside the row where that page puts its actions.

### A detail page kept its own big title and back button (Backups)

One backup opened inside the Backups page from a signal: the page drew a second `h1` (the backup code) and a "Go back" button under the page header. A detail held in page state cannot reach the crumb, which `main.rs` builds from the route.

*Avoid:* a detail view is a route (`#/<server>/backups/<code>`, `#/<server>/cases/<no>`), and `main.rs` adds it to the `detail` crumb list; leaving it is the crumb link, and a delete goes back with `set_hash`.

### A hand-made dialog, close mark or back button drifted from the others.

About 18 dialogs repeated the frame (role, focus, Escape) and used the characters ✕ × ▲ ▼ ←.
*Avoid:* a dialog is `common::Modal`; a close, move or back button shows a Brim icon (`close`, `arrow_up`, `arrow_down`, `arrow_left`) or `common::Back`.

### Every list had its own drag, and the make-room shift was a fixed height

Native drag, `HoldDrag` and `Grip` each moved rows their own way, and `Grip` shifted the rows between by one height and one gap. In Channel Setup and the saved messages list the rows have different gaps and sit in several containers, so the room and the landing place did not match the later layout (a jump at the drop). *Avoid:* every sortable list uses `Sorter` (`Grip` is its three lines) from `common.rs`; the maths is `sortplan::plan`, which reads all rows (also in other containers, `data-sort` on the root) at the start, shifts the rows between by the height of the held row plus its own gap, and gives the neighbours of the landing place (`Landing`) to the page. The page maps neighbours to its own data (`landing_place` in `channels.rs`, `landed` in `msgcats.rs`). A row that is a block (`data-b`) carries the rows after it. A new list gets a test in `sortplan.rs` for its shape (gaps, containers, blocks). The first `data-b` of a category must be read when the pointer goes down: set it with a closure so a closed category reports 0.

### One header, one tab row, a crumb instead of "Go Back"

**One header, one tab row, a crumb instead of "Go Back":** every page header is `Head` (`common.rs`); a detail page passes `up` so the crumb reads "Module › Parent › Page" (Filters sub pages, cases; the Permissions dialog shows its own `.crumbline`); every tab row is `PageTabs` with `Tab::link` (route) or `Tab::state` (page state). No own `<div class="head">`, no "Go Back" variants (ghost button, `.card .back`, `.casepage > .back`), no hand-built tabs. Tabs: a quiet row, an orange underline (`border-bottom-color:var(--primary)`) on the open tab, no pill box, never wraps, scrolls sideways. `tools/ui-sizes.mjs` fails on `class="head"` or `class="tabs"` outside `common.rs`, and when the `.tabs` rules lose the underline or get a fill; the e2e sweep checks the open tab's computed bottom border and background on every page with tabs. Channel Setup's `.seg` switch is a declared exception, not a `.tabs` row.

### One searchable picker for channels, roles, categories and members

- Choose a channel, role or category with `form::ListPick`, never a native `<select>`, a plain text or ID box, or a `<datalist>`. Many of them are chips plus the same `ListPick` (`channels`/`categories`/`roles` kinds). Choose a member with `UserPick` (`form::one_member` for one). "Pick, then Add" controls keep the pick in a signal, not a `NodeRef` to a select.
- Root cause of the empty Channel box on Publish panels: `ListPick` was an `<input list>` with a native datalist. Firefox shows no list on focus or click, only after a key, and no arrow, so it looked like an empty text box; Chrome opens it, so tests missed it. `ListPick` now draws its own list (opens on focus, filters, arrow keys, Enter, Escape) because browsers differ on native lists.
- *Avoid:* a new field for a channel, role, category or member uses these pickers. `tools/ui-sizes.mjs` fails on a datalist input (only the time zone box in `msgrules.rs` may keep one) and on a `<select>` for a channel, role or category. `tests/e2e/dashboard.js` opens the Publish panels picker, filters it and clears it.

### The buttons at the foot of a window stood against each other

The class `acts` had a style only in some places (in a `.row`, in the question box). A window that used it alone got no gap.
*Avoid:* a row of buttons has the class `acts`, styled once for every place; a window adds only its alignment.
*Check:* `tools/ui-centring.mjs` (the shared `.acts` rule with a gap) and the gap measure in `tests/e2e/unsaved.js`.

### The same control written by hand in many places

Twenty close crosses had their own classes, sizes and places. A control that repeats is one shared part (`CloseButton`). `tools/ui-centring.mjs` catches a hand-written cross.

### The tab row has one sliding bar

`PageTabs` (`common.rs`) measures the open tab and sets `--tx` and `--tw` on the row. `.tabs::after` is one orange bar that moves with `transform: translateX` and grows with `width` (it is absolutely placed, so nothing else moves; a moving `left` was a layout shift in every frame; not `scaleX` on a 1 px box, see "The tab line was wider than the text"); content under the row fades in with opacity (`tf-a`, `tf-b`). Without the measure the open tab keeps its own orange border. *Avoid:* no second underline on a tab row; no stretched tiny box for the bar. The row stays while its tabs switch (see "A route tab built the whole page again"), so it slides from its own last place; a row built new puts the bar in place with no motion (`data-still`). A test of the orange line reads the bar when the row has `data-slide` (`tests/e2e/dashboard.js`).
