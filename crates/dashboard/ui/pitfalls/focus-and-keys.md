# A key, a focus or a click did not do what the person meant

When: You handle Enter, Escape, a shortcut, focus or `change`, or add a dropdown or popup.
Do: Enter goes through `common::is_enter`. Focus opens nothing. A select only picks; a button acts. A shortcut skips text boxes and `contenteditable`. A new screen puts the focus on its headline. Menus close on a click outside, a page change and Escape.
Why: The event also comes from other causes.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### `document.activeElement` does not say which button was clicked

The shared 2FA prompt used `document.activeElement` to pick the control to click again. Safari (macOS and iOS) does not focus a button on click, so the retry could press a different button with its confirm dialog skipped.
*Avoid:* use `common::clicked` (a capture-phase click listener records the control and clears it after the click). Read it synchronously in the handler; after an `.await` it is gone, so capture it first and pass it on (`need_step_up(need, trigger)`).

### A field reached with Shift+Tab ended under the top bar

The top bar is sticky. A browser scrolls a field that gets focus only until it is in the window, so Shift+Tab put a field at the top edge, under the bar. On Filters › Mentions, 10 of 31 fields were covered.
*Avoid:* the page keeps `scroll-padding-top` at the top bar height plus a gap (`:root` in `style.css`). The top bar height is one size, `--header-h`, which the bar and every sticky part and scroll stop read. Do not write the number again.
*Check:* part "Tab under the top bar" of `tests/e2e/dashboard.js` steps back through Filters › Text messages and fails when a field gets focus under the bar.

### A select that acts on `change` fires on every arrow key

In Chrome on Windows and Linux an arrow key on a closed `<select>` changes its value and fires `change`. The "+ Role" picker added every role arrowed past.
*Avoid:* a select that creates or adds something only picks; a button does the action (`kind to add` + "+ Add", `role to add` + "+ Role" in `channels.rs`). A select that only sets a value saved later (settings forms) can keep `on:change`.

### An effect on a new input runs before its `prop:value` is set

An `Effect` on the input's `NodeRef` (Channel Setup's rename box) ran before `prop:value` was applied, so `select` selected an empty box and typing added to the old name. A `select` in `on:focus` had the same problem.
*Avoid:* an effect that needs a new input's value sets it first (`i.set_value(..)`, then `focus` and `select`).

### Enter that confirmed an IME word also submitted the box

For Chinese, Japanese or Korean, Enter picks the candidate word and fires `keydown` with `key == "Enter"` and `is_composing` true (keyCode 229 in older browsers). Every `if e.key == "Enter"` handler submitted or broke the line mid-word.
*Avoid:* a handler that acts on Enter calls `common::is_enter(&e)`, never a plain `e.key == "Enter"` check.

### Escape did nothing while the text box kept the focus

Toolbar buttons keep the cursor in the text box (`mousedown` + `prevent_default`), so a popup opened from them never had focus and its `keydown` never saw Escape.
*Avoid:* Escape for the builder's popups is one `window_event_listener` (removed `on_cleanup`) that closes the top popup first.

### Lists open by themselves

`ListPick` opened its list on every focus, and `Modal` puts the focus on the first field when a dialog opens. A dialog whose first field is a picker (the Feeds "Change" dialog, the Discord logs "Pick a channel" dialog) opened with the list already over it, and any other code that calls `focus` on a picker did the same. *Avoid:* focus never opens a list or a popup. `ListPick` opens on a click, an arrow key, a typed key, Backspace or a paste; a typed key starts an empty search. A new popup follows the same rule. `tests/e2e/dashboard.js` (`listShut`) opens both dialogs at desktop and phone size and fails when a list is open before any click, or when the focus is not in the picker.

### The `/` key left the message editor

The header search takes the focus on `/` unless the key goes to an input, a textarea or a select. The message editor is a `contenteditable` box, so a typed `/` moved the focus to the search box and the rest of the text went there: a link such as `https://example.com` could not be typed in any message. *Avoid:* a global key shortcut must also skip a `contenteditable` target (`is_content_editable()`); test it by typing the key in the message editor.

### The account menu stayed open after a choice

The account menu and the bell are `<details>` in the header. A link in them changes only the hash, so the menu stayed open over the new page and moved with its button when the header changed. A tap outside did not close it. The Feeds ⋯ menu stayed open too, because the rule covered only the header.
*Avoid:* `close_menus` (main.rs) closes every open header `<details>` and every row ⋯ menu (`details.rowmenu`) on a click outside its own button, on a hash change and on Escape. A new dropdown is a `<details>` inside `header` or with class `rowmenu` and gets this free; a dropdown made another way must close on the same three events (the message builder's popups have a `.popbg` backdrop).

### The keyboard started over on each step of the setup

A press on "Next" takes the pressed button out of the page. The browser then puts the focus on the page itself, so each step began again at the header links, and a screen reader said nothing of the new step.

*Avoid:* where a view changes its whole screen, move the focus to the headline of the new one (the screen effect in setup.rs).

*Check:* the part "chosen in the steps" of `tests/e2e/setup.js` goes on with the Enter key and finds the focus on the headline.
