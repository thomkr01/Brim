# A size, page width or screen scale was set by hand

When: You set a font size, a page width, a zoom or a card grid.
Do: Use the tokens, `--w-wide` and `Cards`. Fixed equal cards go in `.home-grid`. The scale stops at 1.25. Under the zoom write `var(--vh)`, never bare `vh` or `vw`.
Why: Each page chose its own number.
Check: `tools/ui-sizes.mjs` in CI job `dashboard-ui` for tokens, page width and scale.
Seen: web app.

## Cases

### A password manager's button sat far from the 2FA code field

The screen scale was a `zoom` on the page root. A password manager places its button from the field's `getBoundingClientRect` (already scaled), and the button sits under the zoomed root too, so the place was scaled twice (at 1.25 about 25% too far right and down; Firefox and Chromium). *Avoid:* the zoom sits on `#app` in `index.html` (the app mounts there, last in body), never on `html` or `body`, so anything a browser extension adds keeps real pixels. Check that a button placed from a dialog field's rectangle lands on it.

### Cards move up, no holes; one add button

**Cards move up, no holes; one add button:** the settings grid must not be a CSS grid (a short card left a hole beside a tall one) and not CSS columns (they rebalance on every height change, so a growing card jumps columns under the cursor). `Cards` (`common.rs`) splits the list once into two fixed columns (first k left, rest right, balanced by rows per card via `split_at`); each column is a flex stack, one column below 900 px, same order as the list. Every add button is `AddButton` (green pill, circle plus, a text naming the thing); no green "+", ghost "+ Add", dashed wide box, `Empty` dashed button or grey dashed preview button. `tools/ui-sizes.mjs` fails if `.cards` becomes a grid, on a button text starting with "+" or `label="+` outside `common.rs`, and on a `dashed` button class. e2e selectors use `button.add:has-text(...)` (the plus is its own span, so `text-is` does not match).

### Channel Setup list is compact; set-up buttons: Compact list (owner rule).

- **Compact list (owner rule).** Its row rules (lines starting `.cs .tr`, `.cs .slot` or `.cs .nm` in `style.css`) do not follow the 4 px scale or padding tokens; `tools/ui-sizes.mjs` skips only those lines (`CS_LIST`). *Avoid:* do not make these rows larger. Other Channel Setup rules (panel, dialogs, toolbar) still follow the scale.

### Every page had its own sizes

`style.css` had 25 font sizes, 16 corner radii and 56 paddings, and 14 pages set sizes inline with `style="..."`.

*Avoid:* a size comes from a token: text from `--fs-*` (generated into `design/tokens.css`, plus `--fs-figure` and `--fs-page-title-phone` at the top of `style.css`), padding from `--space-*`, corners from `--radius-*`. `0`, a percentage and `em` (relative to a token) are fine. A page never sets a fixed `style="..."`; it uses a class (`.grow`, `.fullrow`, `.vstack`, `.center` ...). A computed style (a colour, a position, a CSS variable) is fine. `tools/ui-sizes.mjs` fails CI otherwise. A new size goes into the design system first. `#/ui` shows every block and size: check a change there.

### Everything looked tiny on a big monitor

Fixed pixel sizes made a 2560 px monitor show a small column of 14 px text.

*Avoid:* the screen scale is one `zoom` on `#app` (`--z` set on `:root`), stepped by window width through `--z` (`design/README.md`, "Screen scale"). Chrome and Firefox do not zoom `vw` and `vh`, so a bare `100vh` is `--z` times too tall; use `calc(N * var(--vh))` / `var(--vw)`. Window coordinates (`getBoundingClientRect`, `client_x`, `scroll_y`, `inner_width`) are real pixels, while a `left`, `top` or `--dx` set from them is a zoomed length: divide by `screen_zoom` (`common.rs`) or the popup lands `--z` times too far (tooltips, the message editor's emoji and variable menus). Ratios inside one rectangle (the colour picker) are fine. `tools/ui-sizes.mjs` fails on a bare `vw`/`vh` and on a second `zoom` in `style.css`.

### Five text sizes

`page-title` (44, 32 on a phone), `figure` (26), `section-title` (18: headings, card titles, crumb, brand), `ui`/`ui-strong` (14: body, buttons), `caption` (12: help lines, chips, table headers, code). The old 11, 13, 15, 16, 17 and 19 px tokens are gone from the Dashboard group; a rule that needs a size picks the nearest of the five. `tools/ui-sizes.mjs` fails on any other `var(--fs-*)` in `style.css`. The landing page types (`headline`, `lead`, `body`, `small`, ...) belong to the website part of the design system and are not touched.

### One page width: What went wrong

**What went wrong:** three widths. Cards pages (and Channel Setup) widened through `main:has(.cards, .gcards, .cs)` from 2300 px; others stayed at 1200; lists, `details.how`, `.mcard`, `.feeds`, `.stack` used a 900 px `--w-narrow`. A page jumped wider when its cards loaded, and "How it works" was narrower than the cards.
**Rule (owner):** the content width is one token, `--w-wide`, set only on `:root` and stepped only by window width (1200 px, 1600 px from 2300, up to 2300 px from 3200; all at scale `--z`). `main` uses it; every block inside a page fills `main`. Never set the width from page content (`:has(...)`); never give a page-level block its own `max-width`. Only dialogs, previews, fields and small forms inside a block may be narrower. The server list has no sidebar, so it is wider than server pages below 1500 px; same token, not a second width.
**Check:** at 1366, 1920 and 2560 every server page's `main` content box has the same width and its direct children fill it, also while loading.

### Page widths and rhythm

**Page widths and rhythm:** the page column is `--w-wide` (1200 px, set on `main`; see "One page width" for the wide steps). There is no narrow column. Gap between blocks (header, tabs, cards, stack items) is 24 px, inside a card 20 px. `tools/ui-sizes.mjs` fails on a `max-width` of 800 px or more that is not `var(--w-wide)`. Dialogs, previews and fields smaller than that keep their own max-width.

### Screen scale stops at 1920: `zoom` above 1.25 made a 2560 px window look zoomed in.

- **`zoom` above 1.25 made a 2560 px window look zoomed in.** *Avoid:* the scale stops at 1.25 from 1920 px up; more width is margin. `tools/ui-sizes.mjs` fails on a `--z` above 1.25.

### Text case

**Text case:** field titles come from setting names, so `.row label::first-letter` makes them sentence case (not `capitalize`, which gave Title Case). Only chips are upper case; type button and heading text in sentence case ("Confirm", not "CONFIRM").

### The front page bar broke the size check

The bar rule wrote `padding:... calc((100% - 992px) / 2)`; `tools/ui-sizes.mjs` allows no raw pixel value in a padding, so dashboard-ui failed on main. *Avoid:* a width you need inside a padding is `--w-wide` (never a raw value or a new property that only hides it). Run `node tools/ui-sizes.mjs` before every push that touches `style.css`.

### Wide columns, loading names, mention text: Home cards touched in 3 and 4 columns.

- **Home cards touched in 3 and 4 columns.** The later `.home .card { margin:0 }` has the same weight as `.cards .card` and won. *Avoid:* the shared rule uses `main .cards .card`.

### Wide windows.

Above 1920 px the width goes to columns: `--w-wide` widens (1600 px from 2300, up to 2300 px from 3200) and `.cards` becomes CSS columns (3, then 4). A card that grows can push the next card into the next column; by design, wide screens only. *Avoid:* never put a page with its own grid under `.cards`.
