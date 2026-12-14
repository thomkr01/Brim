# Pitfalls: Dashboard UI notes in the root file

Index and rules: [PITFALLS.md](../PITFALLS.md).

**The MCP tokens page said "No tokens yet." when the list did not load.**
The owner could decide there was nothing to revoke while live tokens existed. *Avoid:* a list keeps a `failed` signal from its load. The empty fallback shows "Could not load ..." with Retry when it is set.

See [crates/dashboard/ui/PITFALLS.md](../crates/dashboard/ui/PITFALLS.md) for the two worst ones (#143): a `>` in a `view!` attribute ends the tag, and reading a signal after its page is gone crashes the whole dashboard. Also:

- **List closures that call `.get`** rebuild every child on each change and kill CSS transitions (#99). *Avoid:* read per element with a `Memo` and `class:`.

- **The UI crate is not in the cargo workspace.** `cargo clippy` at the root does not check it. *Avoid:* run `cargo clippy --target wasm32-unknown-unknown -- -D warnings` in `crates/dashboard/ui`.

- **The debug wasm is about 100 MB** and makes the page close silently in Playwright. *Avoid:* use `trunk build --release` for screenshots and the e2e sweep.

- **A refused save vanished with the toast** (8d72d50). *Avoid:* an error the user must fix stays up until it is fixed or clicked away.

- **Auto Setup's steps read their state from the toast text** (#151). The toast closes itself after 3 s, so "Running" and "Done" vanished and the steps never stayed green. *Avoid:* keep a run's state in its own signal and show the result in the page. The toast only announces it.

- **Pages everyone may open still need greyed write buttons.** Lockdown was `Full` for viewers, and History's Roll back, Overview's Fix buttons and system switches looked usable although the server refused. *Avoid:* grey the write buttons for levels that cannot write.

- **A user choice kept only in the DOM is lost on reload.** The light/dark toggle only set `data-theme`, so a reload went back to dark. *Avoid:* save a choice the user makes in the UI (here in `localStorage`, read again in `main`).

- **A dropdown option's `selected=` stops working once the user has picked** (#158). The attribute only sets the default, so after Cancel the dropdown still showed the old pick. *Avoid:* use `prop:selected=` on every `<option>`, and `prop:value`/`prop:checked` on inputs (done in `form.rs`, `embeds.rs`, `lockdown.rs`; no plain `selected=`/`checked=`/`value=` bindings are left). The e2e sweep picks a channel on Logging, presses Cancel and checks the dropdown. It waits for the page to load first, because a pick made before the config arrives is overwritten by it.

- **Role names from Discord already start with `@` for @everyone** (#158). The dashboard added its own `@` and showed `@@everyone`. *Avoid:* trim a leading `@` before adding one (done in `form::items` and the `md.rs` role mentions; `recovery.rs` and the wizard's ticket pings already did). The bot never writes a role name after `@`.

- **The toast looked like two pieces.** A coloured `border-left` on a rounded box curves at the corners, and the absolutely placed progress strip starts inside that border, so the two met as a hook. *Avoid:* one colour mark per box. Put strips and edges inside an `overflow:hidden` box with `left:0; right:0` and no border on that side. Also `cargo fmt` in `crates/dashboard/ui` reformats unrelated files; revert them before committing.

**The verify page's button stayed dead after a lost connection, and the raid page was wider than a phone.**
The verify script caught a bad answer but not a failed `fetch`: with no connection the button stayed disabled with no text. A 32-character name with no space ran out of the raid report page at 375 px. Server-made pages were tested only on the good path at desktop width. *Avoid:* a script on such a page wraps `fetch` in `try`, shows a message and frees the button; the page body has `overflow-wrap:anywhere`. Only the verify page and the raid report page are server-made with a script or a list.

- **A reply was written into the message opened after it.** `save` wrote `cur` after its awaits, so switching to another message mid-save put the first one's id and Sent state into the second. *Avoid:* an async reply checks that the same item is still open (an open counter) before it writes page state.

- **Auto Setup lost its "running" line.** The simpler Auto Setup page dropped the `<Working />` line, so a one-minute run showed nothing until the result. *Avoid:* every action that can take more than a few seconds shows the shared `Working` indicator while it runs.

- **A loading message blinked instead of using `Working`.** The Update page's queued note had no moving indicator. *Avoid:* a loading message or status line uses the shared `Working` component; only an item that is itself loading (placeholder bar, running step) may pulse, through the one `.skel, .checks li.run` rule in `style.css`.

- **Loading dots blinked or froze with system animations off.** `.working` swapped the glide for an opacity pulse under reduced motion. *Avoid:* `Working` keeps its normal movement under reduced motion; only that component is exempt from the global reduced-motion rule.

- **Reduced-motion rules.** Animations are always on. There is no motion switch and no `data-motion`; a new rule must not stop animations for any setting. Only the hover lift may be removed.

- **The Wizard restarted at step 1 after a visit to another page.** The step and the Auto Setup picks lived only in signals of the open page. *Avoid:* state a person builds up over several steps is kept per server in `localStorage` (`wizard:<guild>`), cleared at the last step; never put a secret there. Unsaved edits inside a step's own cards are still lost.

- **The Update page's time left and bar only moved with the server answers.** Both were worked out from the server's whole-second step time once per poll, so a slow answer froze them and the native `<progress>` jumped. *Avoid:* a running timer counts on from the last answer with the page's own clock (250 ms tick) and the bar is a `.pbar` with a 1 s linear width transition.

- **Channel Setup showed the Channels grid under the Roles and Server tabs.** `.cs-grid` sets `display:grid`, which beats the browser's `[hidden]` rule, so `hidden=` did nothing (same for any element with its own display rule, such as the role picker). *Avoid:* `style.css` ends with `[hidden] { display:none !important; }`; a new class with a `display` value needs no extra rule for `hidden`. The browser test switches the tabs and checks that the grid is gone.

- **Spacing was off the 4 px grid in 233 places.** Tokens such as `space-6`, `space-10`, `space-18` and raw 2, 3, 6, 10 or 14 px values were used for margin, padding and gap. *Avoid:* every spacing is 4 px or a multiple of 4 (see `design/README.md`); `tools/ui-sizes.mjs` fails on a spacing off the grid, in `style.css` and `bundle.css`. A border or ring width uses `--stroke-2`, not a space token. A control whose inner offset changes (the toggle knob: track 44x24, knob 16 at 4 px) gets its size changed with it. Not covered by the lint: `em` spacing and positions set from Rust (`left`, `top` of popovers).

- **A wizard preset that is not on a card changes settings the owner never sees.** The first presets were two hidden switch names in `Card::preset`. *Avoid:* the wizard fills the values of `profile.json` for the section's paths that have no saved value, and a test fails for any value that is on no card (`wizard::tests::every_recommended_value_is_on_a_card`). A card that holds a number or a choice shows it with the schema's own field, so it saves with the same range check.

- **A wizard with a card of options for every protection was too hard to read.** The owner wants it simple: one switch and one sentence per protection (`security_step.rs`), the values from `profile.json` filled without being shown, all tuning on the module pages. *Avoid:* a new protection gets a row in `security_step::ROWS` and values in `profile.json`; a test fails for a value in a section with no switch (Misc fills its own). Nothing is added as a card field or an action picker in the wizard.

## The preview did not start level with the editor's message (2026-11-25)

On a message page the preview card began at the hint, the editor card at the toolbar, so the two Brim rows sat at different heights. *Avoid:* on a wide screen the two cards share the rows of `.msplit.two` (title, hint, toolbar, message, add buttons) through `subgrid` in `style.css`; each part names its row, and the preview's body sits in the message row (the text box row in JSON view). A new child of the editor card needs a row there, or it lands on top of another. The front page scenes (`.builder`) and the phone layout keep the old flow.

## Two columns at 1000 to 1070 px broke the editor (2026-11-25)

The message page split into two columns from 901 px, but the page keeps a 285 px menu, so each column was about 240 px at 1000 px and the editor text wrapped one letter per line. It was already so before the level change (the columns were never changed). *Avoid:* judge a split by the room left after the menu, not the window width: `.msplit.two` is two columns only from 1280 px and stacks (preview under the editor) below that. Check a layout change at 1070, 1000 and 800 px in a real browser, since 1070 px is the owner's window.
- **A new component class named `ring` took over the old score ring.** The chart ring of the statistics used `class="chart ring"`, and `.ring` already is the score ring in `style.css` (136 px, grid, animated), so the chart collapsed to a 150 px square. *Avoid:* `grep -n "\.name" crates/dashboard/ui/style.css` before a new class name, and prefix a component's classes with its own name (`donut-`, `chart-`).

## An unbraced attribute with an operator froze the page
In a Leptos `view!`, `disabled=ii == 0 aria-label=...` is mis-parsed and the page re-rendered without end. *Avoid:* brace every attribute expression that is not one plain name: `disabled={ii == 0}`. Find such a freeze with a CDP `Debugger.pause` on a dev `trunk build`.
- **The drop line class `line` hit `.cs .line` (12 px top margin) and made the list jump on release.** The shared drag marked the row with the line using the class `line`. Channel Setup already has `.cs .line` for info paragraphs, so every row under the line sat 12 px lower while it showed and snapped back on release. *Avoid:* the drag uses `dropline`. Same rule as `ring`: search `style.css` for a class name before you use it on rows that sit in an old page, and step through a drop frame by frame (row tops before and after release must match).
- **A row that is re-drawn after a drop fades its selected look in again, and a drop into another list lands a few pixels off the glide.** The page draws new row elements after the drop; a selected one started plain and faded to selected in 200 ms, which looked like the box jumping away and back. Rows without `data-key` also could not glide the last few pixels (the gap between lists). *Avoid:* every sortable row carries `data-key` (the item id); `Sorter` puts `body.dropped` for 500 ms after a drop so new rows show their look at once.
- **A drop line drawn on a row rides with the row.** The line was the `::after` of a neighbouring row, so it moved with that row while rows made room (it travelled), the carried box covered it, and it needed one offset rule per list. *Avoid:* the drop mark is one `.droplin` element on the page (in `Sorter`), an outline of the held row: it fades out, then fades in at the place the row will land, in the room the other rows made. New lists get it for free.

- **The CONGRATS line wrapped in a narrow preview or editor.** The first confetti and then the last one are dropped by container queries on `.md` and `.ed`, with limits in em that were measured (the word and the confetti have different widths in the preview, the desktop editor and the phone editor). Guessed limits dropped a confetti too early. *Avoid:* when the icon size, the letter spacing or the word changes, measure again: find the smallest box width where each case stays on one line, and set the limits in `style.css` to those widths.
- **A wizard card was wider than a phone screen.** A flex item (`.split > div`), the preview (`min-width:220px`) and the text inputs kept their own minimum width. *Avoid:* a flex item that holds inputs gets `min-width:0; max-width:100%`; a fixed `min-width` uses `min(…, 100%)`. Check each wizard step at 390 px and 320 px.

- **A component that provided a context the app already provides killed the dashboard** (2026-12-03). `Landing` gave an empty server list to the page header. It wrote that list into the shared parent scope, over the app's list. After the person opened the front page (logo) and went back, every server page header read the dead list and the app stopped; only plain links still changed the address. *Avoid:* never call `provide_context` for a type the app already provides from a child component. A scene that needs its own value passes it as a prop. The e2e sweep opens the front page, goes back and opens a server.

- **A switch row with a grey details line showed the line first, then the label, and dropped the switch.** In `.row.tog` the CSS orders the label (1) and the switch (2), but a loose `span.muted` has the default order 0, so it came first and took its own width (command settings popup, Permissions page). *Avoid:* put the label and the grey line together in one `div.tt` inside the row; `.tog > .tt` keeps them left and the switch right. Never add a loose child to `.row.tog`.

**The Update page showed a shell command for the owner to paste into the server.**
A hijacked dashboard (or one changed in transit) could swap the command for a harmful one, and the owner would run it with full rights on the server. *Avoid:* the dashboard shows no command to run, in a page, a toast, an API error or a log line. It says what is wrong and names the section of DEPLOY.md in the Brim repository on GitHub, in plain text with no link (a link can be swapped too). The commands live only in DEPLOY.md.

- **An empty number field showed "Must be between ..." in red.** `range_error` read an empty field as 0. Empty means off or the default, so the note was wrong (seen on the permit Limits tab). *Avoid:* the range note shows only when the field holds a number.

- **History rows showed Discord markup (`(<@id>)`, `-> config vN`, backticks, `<#id>`).** `by_line` writes the change note for the Discord log, where the mention renders as a name and the version is useful. The History row stored the same raw text, but it already shows who and the version, so a member saw bare ids, the version twice and printed backticks. Root cause: one stored note, two readers, and the page printed it as is. *Avoid:* the page's reader cuts the markup only the log needs (`regexp_replace` in `api::history`); test `history_lines_have_no_mention_or_version_note`. A new reader of `dashboard_audit.text` must do the same.
- **Overview cards: the last one sat alone on a third row.** The tile grid had a rule that moved the 6th card to column 2 (and the 9th at medium width) so nine cards read as 5 + 4 centred. A tenth card (Community) was added and the rule stayed, so row 2 was offset and the last card wrapped alone. Root cause: a layout rule tied to a card count. *Avoid:* `.tiles` is `repeat(auto-fill, minmax(280px, 1fr))` with no `nth-child` position rule, so any number of cards fills each row with what fits at any width, and an incomplete last row stays left-aligned. A new card needs no CSS. Never write a grid rule for a card count or position.

- **One word named three different things.** "Cases" was the moderation cases, the list of tickets and the anti-nuke incidents, so the menu, search and replies could not tell them apart. *Avoid:* one name per kind of thing in every text: "Cases" only for moderation cases with a case number, "All tickets" for the ticket list, "nuke incident" for what anti-nuke opens. A new page or text that names a thing uses the name its kind already has. Check: a search of the texts for the word before a new label goes in.
- **A version on the Update page linked to its commit, not its release.** The shared link part (`update::version_link`) was copied from the older list rows, which linked each build by its commit, and a reader of a version expects its release. *Avoid:* every version link goes through `update::version_url`: the release page of the tag for a listed release, the commit only for a build that is no release. A link names the thing its label names; the unit test and the e2e step check the target.

- **One settings section shown as two sidebar pages.** Panic Mode was one `panic` section, shown under Auto Mod and under Anti Nuke with two titles and two Start buttons. A save on one page changed the other, and owners did not see that. *Avoid:* one section has one sidebar page. Use `pg(...)` and a `part` to split the cards of one section over pages only when each card belongs to that page alone (the `misc` cards on Bot settings and Moderation > Settings, listed once in `schema.rs::MOD_SETTINGS`). A field that two pages need lives on one page and the other page links to it.

- **An off switch said one thing, the page another.** The module page said "Nothing below runs", the pages of an off module still showed their parts as on, the Overview switches turned a protection off with no question, and a reaction-role menu of an off module answered "This menu is out of date". Root cause: each place wrote its own off text, and some had none. *Avoid:* what a switch stops is written once, in `modules.rs::off_effect`. The confirm question of every switch (menu, module page, Overview), the module page line and the off banner (`OffBanner` in `page_top`) all read it. A new switch adds its line there, and a reply to a member names the real reason, never a general fault.
