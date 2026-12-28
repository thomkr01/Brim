# A view was made again and lost focus, fold, cursor or animation

When: A view closure reads a signal that changes while people type, or you write the key of a list.
Do: Read only what decides the shape, through a `Memo`. Read other values in the child. Keep the focus by its `aria-label`. An item that can change reads the current item from the source. A key reads an id that is a number too.
Why: Each read in a closure makes the whole part again.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs, web app.

## Cases

### A keyed row did not show what was added to it

The appeal rows were keyed by id and status. An added answer or question changes neither, so the old row stayed.
*Avoid:* the key holds all that the row reads once and that can change. Test: `an_added_answer_draws_the_row_again`.

### A list keyed by a text read of a number showed one row (2026-11-29): The Ended giveaway rows were keyed with `s(&r["id"])`. `s` reads only a JSON string, so a numeric id gave the empty key for every row. `For` and `eased` treat rows with one key as one row, so only the first giveaway showed.

**The Ended giveaway rows were keyed with `s(&r["id"])`. `s` reads only a JSON string, so a numeric id gave the empty key for every row. `For` and `eased` treat rows with one key as one row, so only the first giveaway showed.**
**Fix:** key the rows by `r["id"].to_string()`, which reads a number too. Found in the Giveaways Ended list; the same helper is used for keys elsewhere, so check any new `For` on a numeric id.
**Rule:** a key for `For` or `eased` reads the id with a function that handles its type. A key that reads a number through a string-only helper gives every row the same key, and the list shows one row without any error.

### A list keyed by id kept the first view of each item.

The Overview's `<For key=id>` built a row once, so after a Keep or a Fix the row showed its old text, lines and buttons while the server already sent new ones (found while taking pictures of the Keep flow). *Avoid:* when an item with the same key can change, its children read the current item from the source signal (`pages::now`, a `Memo` per item), or the key holds what changes. Check the other keyed lists that show server text the same way.

### A list that redraws on every change: After a keyboard move the open categories closed and focus was lost.

**After a keyboard move the open categories closed and focus was lost.** The page's `list` closure read the row count, so each change of the rows built the list component again, with new state. *Avoid:* read only what decides the layout (a `Memo` of "any rows"); keep the screen reader's live region outside the redrawn part; after a move put the focus back on the moved row (`ui/src/embeds.rs`, `ui/src/msgcats.rs`).

### A page that read its data again faded in again and restarted its loading dots

The Update page blinked during an update. Each poll answer (every second) drew the whole page again, and each time it faded in and its "Updating" dots started over.

Three causes worked together:
- The page's top switch between loading and loaded read the whole data signal (`data.with(Value::is_null)`). Each poll answer ran it again and built every card new.
- `ease_loads` took any removal of a loading sign (`.working`) as the end of a load and faded in all parts added with it. A card drawn again with its "Updating" sign removed one sign and added one, so the whole page faded in again.
- The loading dots are a CSS animation. A new element starts its animation at the start of the round, so dots drawn again jumped back.

*Avoid:* a switch between loading and loaded reads a `Memo` of the empty state, never the whole data. `ease_loads` fades in only when a part that held nothing but a loading sign leaves the page; a part with more in it is a redraw. `keep_pace` sets every new `.dots` to the clock's place in its round (`--dots-at`), so dots drawn again go on where they were.

*Check:* `tests/e2e/replay.js` follows the Update page through poll answers and a new step. It fails on any entry fade (`mv-a`, `mv-b`) or entry animation after the page settled, and on loading dots that are off the clock's place in their round.

#### Other pages blinked on a refresh for four more reasons

- A button that saves shows the loading sign. `ease_loads` took the end of that sign for the end of a page load, and it faded in every part that came with it, on the whole page: the lists beside a saved tag, a schedule or a trigger.
- A part kept the class of its entry fade (`mv-a`, `mv-b`). A browser plays the animation of a class again when the part is moved in the page. A new row on top of a list moves all rows below it, so they all faded in again.
- A member name that was not known yet hid the table around it and all that follows on the page, until its answer came. A page that opens waits for its names already (`pageload.rs`), so the rule only emptied pages that were in view.
- The Refresh button opened the page like a new one: outlines, then a fade.

*Avoid:* `pageload::load_ended` is the one rule for the end of a load, and only what comes in the place of the loading line fades in. `motion::play_once` takes the class of a move away when the move ends. CSS never hides what follows a part that can come back after the page showed. A list shows new rows only when the names of their members are known (`records::named`, or `learn_names` with `.await` before the data is set), because a name that comes later changes the width of its column. `pageload::begin_again` keeps a still copy of the page in view until the page built anew is there.

*Check:* the list `READS` in `tests/e2e/replay.js` holds every timer, save and event that reads data of an open page again. `watch` in `tests/e2e/motion.js` fails on a text or picture that goes and comes back, on an entry fade, and on a placeholder in a page that was there. `tools/e2e-lint.mjs` fails on a timer of the web app with no `// replay: <name>` line above it, or with a name that is not in `READS`.

### A page that reads a context signal is rebuilt when the signal is set again

The page closure in `App` read `access.of(p)`. Access is fetched on every page change, and setting a `RwSignal` notifies even for the same value, so every page was built twice (settings, schema, Discord data loaded twice). It was also built before the access answer, so hidden pages still sent requests.
*Avoid:* read a value that is fetched again through a `Memo` (`page_access`), which notifies only on change. Decide what to show before building the page's components.

### A panel rebuilt from every reply loses the focus

Channel Setup's right panel is rebuilt from each reply, so the control just used was replaced and keyboard focus fell to the page.
*Avoid:* a reactive closure that rebuilds controls notes the focused control's `aria-label` before building and focuses the new control with that label in a `request_animation_frame` (`panel_focus`/`refocus` in `channels.rs`). Every control in such a panel needs a unique `aria-label`.

### A picture upload was dropped while the message changed

The webhook fields were mounted by a closure that read the whole message, so each key made them again and disposed the `busy` signal of the upload that ran. The answer then looked like one for a page that was gone: no picture and no error. *Avoid:* mount a part that has its own request through a `Memo` of the one thing that decides whether it shows. Test: none, it needs a browser.

### A route tab built the whole page again (2026-11-25): A tab that changes the address (Tickets, Logging, Lockdown, Appeals, Raids, Join Gate, Raider List, Reports, Whitelist, Anti Spam) blanked the page, faded it in twice and moved the underline late; on Logging both tab rows jumped 43 px.

**A tab that changes the address (Tickets, Logging, Lockdown, Appeals, Raids, Join Gate, Raider List, Reports, Whitelist, Anti Spam) blanked the page, faded it in twice and moved the underline late; on Logging both tab rows jumped 43 px.** The router's one closure followed the whole address, so each tab click built the header, the tab row and the page again; the page loaded its data again (the Logging setup button was gone until then), and `Tabs` built its row again on every access answer, which faded the content a second time.
**Fix:** the router builds from three keys (`frame_of`, `body_of`, `top_key` in `main.rs`): the header follows the address, a route tab row (`tab_group`) stays for all its pages, and the body changes only when its own page changes. Tickets and Logging take their tab as a signal and stay. Tickets keeps every part mounted, so its tab switch does not ask about unsaved edits and its Cases and Stats load again each time their tab opens (`open`), keeping the last list in place meanwhile; Logging builds its one form again for a new part, so it still asks. `Tabs` reads the access through a memo.
**Rule:** a page that switches parts by the address takes the part as a signal; do not put it in the router's key. Signals that a list or effect makes for later runs belong to an outer owner (`eased` in `common.rs`): an effect run drops what its run before made, and a later read panics with "already been disposed".

### A row list that reads the saved settings closes every open row (Commands)

The Commands rows are `<details>`; a list closure that read the per-command settings rebuilt every row on each save and folded the one being read.

*Avoid:* the list closure reads only what changes the rows themselves (command list, filter, whether the settings loaded). A row reads its own setting in a small closure (`entry("prefix")`), so a save changes two chips and nothing else. A button or tick box inside a `<summary>` stops the click (`stop_propagation`, plus `prevent_default` on a button) or the row opens with it. The settings are for the server last opened: the page names that server in the dialog and shows the controls only to its owners after the settings loaded.

### A row that stayed in a keyed list showed its old state

A list keyed by id draws a known row once. After a second Load, a reverted action in Revert Center kept its old box, and an ended giveaway kept its old winners after a reroll. *Avoid:* put what changes in the key, or read the row again from the list (`pages::now`). Test: none, it needs a browser.

### A text box typed in place lost the cursor on every key

The Message Builder types on the message itself (`contenteditable`). A view that reads the whole message rebuilds every box on each key, and setting a box's HTML while it has focus puts the cursor at the start.
*Avoid:* rebuild the editor only from a `Memo` of the message's shape (embeds, fields, inline flags, buttons per row), never from the text. Each box (`Ed` in `embeds.rs`) writes its HTML only while it lacks focus and only when the text differs. The box handles Paste and Enter, so no other page's HTML gets in.

### Each key in the name of a message read its rules again

The Automation tab of a message followed a derived signal over the whole message, so each key in the name sent four requests, and the answer wrote over a tag that was being typed. *Avoid:* an effect that sends a request follows a `Memo` of only the id and the version. Test: none, it needs a browser.

### Emptying a text box stopped the page

The editor showed the text above the embed only while it had text. When a person deleted the last character, the page removed the box inside its own input event, and the page stopped with `unreachable`.

*Avoid:* do not tie a text box to its own content. The box stays until another message is opened (`above` in `message_live`, `crates/dashboard/ui/src/embeds.rs`).

*Check:* in a browser, open a message with this box, empty the box with the keyboard, and look for page errors.

### Reading `access` inside the route closure rebuilt the page on every access fetch.

`module_of(.., |k| access.of(k) ..)` ran inside the `move ||` that builds the page, so it tracked `access.pages`; access is fetched again on each page change, so the page was rebuilt a moment after it appeared and typed text was lost. The `page_access` memo exists to prevent this. *Avoid:* inside the route closure read access only through `page_access`; wrap any other access read in `untrack(..)`.

### The month calendar jumped to this month after each pick

The closure that listed the time lines read the whole rule for their count, so each edit built every line again, with a new month state and no keyboard focus. *Avoid:* a list or a part that holds its own state gets its count and its kind through a `Memo`.

### The rescue key button kept its first label

`busy_label` takes a fixed text. A label picked with `signal.get()` in its argument is read once, when the view is built, so the Rescue key button said "Make rescue key" when a key already existed.

*Avoid:* put the call in a closure when the label depends on a signal: `{move || busy_label(busy, if x.get() { "A" } else { "B" })}`.

*Check:* search for `busy_label(` with `.get()` in the label argument; each such call sits in a `move ||` closure.

### The update bar moved in steps

The Update page built its card again on every poll answer, so the bar was a new element each time and started at its new width: no glide. *Avoid:* the card is built again only when something but the step's clock changed (`still` in `update.rs`). It uses the wizard's bar (`.wizprog .line`). It is never full while the update runs.

A later fix still jumped a little. The bar was set four times a second and each set started a new CSS glide, so the speed changed at each tick. Each poll answer also set the page's clock back to the server's whole seconds, so the bar stopped for up to a second and then caught up; the "About N left" text went up and down with it. A new step started a fixed glide of half a second. *Avoid:* the page sets the step's start on its own clock once per step (`begun`) and never from a later answer. The bar moves on each frame of the screen (`every_frame`, `glide`): a spring with no bounce eases it into each new pace, and it never moves back. The bar has no CSS transition (`.wizprog.live`). The time left only counts down. `tests/e2e/update_bar.js` records every frame and checks an even pace between answers, no move back, no jump of 2 % in one frame (also at a reconnect and an early finish), and a time left that never goes up.

### Typing in the message editor broke it after the first key.

The live message read the webhook sender from the edited message at its top. Every key changed that message, so the whole live message, with the text box being typed in, was drawn again. The old box was disposed while it still handled the key ("Tried to access a reactive value that has already been disposed"), and the box stopped drawing its marks. *Avoid:* a view that holds text boxes reads only its shape at the top. A value that changes while typing (the sender name and avatar) is read inside its own node (`move || ...`).
