# Typed text or unsaved changes were lost

When: A control clears a box, rebuilds a form, closes an editor, leaves a page or cancels.
Do: Register the editor with `guard::guard`, and close it only through `Editor::close`. Clear a box only after the server took it. A failed save keeps the Save bar.
Why: The way out did not know that something was typed.
Check: `tools/ui-guard.mjs` in CI job `dashboard-ui`.
Seen: web app.

## Cases

### A box that went away kept its text

Withdraw on the appeal page took the "Add to your appeal" box away and kept its text, so every link asked about text that no one could see. *Avoid:* an action that takes a box away clears it, and a refused action leaves the box while it holds text. Test: none, it needs a browser.

### A cancelled 1-click setup dropped the choices of the steps

1-click setup wrote the recommended values into the draft before it asked its questions. A person who pressed Cancel and went on with "Choose myself" found all earlier choices gone.

*Avoid:* a press changes the draft only when the action goes on. 1-click sends its own values (`wanted`, setup.rs) and leaves the draft alone.

*Check:* the part "chosen in the steps" of `tests/e2e/setup.js` cancels a 1-click setup and looks for the choice.

### A comma list split an entry that held a comma

`list` fields show `csv` and save `from_csv`, but Import adds one entry per line, so `hello, world` became two words on the next edit (a phrase filter became two single-word filters).
*Avoid:* a list that holds an entry with a comma shows one entry per line (the `lines` box). A comma typed into the one-line box still splits the entry.

### A form drawn empty kept the old answers

Withdraw on a website form drew the fields again empty but kept the typed values, and the next Send sent them.
*Avoid:* clear the values in the same step that draws the fields again.

### A module switch threw away an open panel

On the Forms page, a module switch in the side menu ran the list read again. The good read wrote `None` over the empty error, which still notifies, so the list was built again and the panel being edited was gone. *Avoid:* clear a read error with `common::read_ok`. Test: `a_good_read_after_a_good_read_draws_nothing_again`.

### A one-click setup dropped unsaved edits

Logging, Catch and Tickets setups rebuild the form from the server after running, so edits typed before the click vanished, and the fresh version meant the conflict check could not protect them.
*Avoid:* `Section` reports its dirty state (`dirty` prop); an action that rebuilds the form is disabled with "Save your changes first" while it is set.

### A press on the chosen chip emptied the picked channel

The chip "Pick a channel" wrote the mode again and cleared the channel with it. *Avoid:* a press on the chosen chip changes nothing. Test: none, it needs a browser.

### A tab press dropped the changes with no question

A tab press disposed what was under the row, and its guard with it. On Giveaways, Greetings and Reaction roles the settings changes were gone, and on Forms > Panels the panel being made. The leave guard only saw address changes.

*Avoid:* `PageTabs` asks through `guard::tab` for every guard made under its row, so a page adds nothing. A hand-built tab row does not.
*Check:* `tools/ui-guard.mjs`, and part "another tab" of `tests/e2e/unsaved.js`.

### A window closed and dropped the changes with no question

The leave guard knew the pages with a save bar. A window or a card with its own Save and Cancel only switched itself off on Cancel, Escape, another row or another tab, so what was typed was gone.
*Avoid:* register the editor with `guard::guard(..)`, end with `.editor()`, and close it or open another item only through `Editor::close`. Compare the draft with what the editor held when it opened, so a value set back is no change. Text that only a Send button sends ends with `.unsent()`.
*Check:* `tools/ui-guard.mjs`, and `tests/e2e/unsaved.js`.

### Close setup left changes behind with no question

The setup keeps its choices as a draft in the browser and applies them on the next visit. It did not use the leave guard. A person turned a protection off, closed the setup and saw no question, and the next visit showed the card as off. The protection was still on.

*Avoid:* a page that holds a choice before it is saved registers with `guard::guard`. A draft that stays in the browser says on the screen that it is not saved. A save on the way out sends only what the person changed, never the values the page filled in.

*Check:* `tests/e2e/setup.js`, parts "leaving with a change" and "leaving a new server with no change", and the UI test `a_leave_names_and_saves_only_what_the_person_changed`.

### Leaving with unsaved edits

- One guard for the dashboard: `guard::guard(dirty, busy, problem, save)` in the page, `guard::leave(then)` for a page's own Back button. Never write a page-local "Leave without saving?" ask. `problem` is the text of what must be fixed first (a missing `{text}`, a JSON error); the dialog then has no Save button.
- A page change is held in `guard::hold` (main.rs router): the address is put back with `replaceState`, the dialog opens one tick later (it closes itself on a hash change). Do not create an `Effect` in a dialog answer: the dialog's view owns it and drops it when the dialog closes; wait with a timeout loop (`settle`).
- Tickets and Logging are hubs like the other modules: parts are NAV keys like `tickets/publish`; `Access::of` reads the part before the `/`.

### Message Builder: Cancel and Save did less than they showed

Cancel restored name, body and channel but not Pings and "Send as", although `snapshot` and the dirty check hold all five, so a picked "@everyone" stayed and was saved later. In the JSON view a text that did not parse kept the last valid body: Save said "Saved." and leaving gave no prompt. A plain Save did not set `busy`, so a double click on a new message inserted it twice.
*Avoid:* Cancel restores every part `snapshot` holds. Save and leaving check the JSON view's error first. Every save sets `busy`, and the bar's Save is disabled while it runs.

### Text typed during a save counted as saved

Custom messages and feed messages took the stored copy from what was on screen when the answer came, so keys typed during the request were not "unsaved" and leaving dropped them. *Avoid:* keep what was sent and set the saved copy from that (`saved` in `embeds.rs`). Test: `text_typed_during_a_save_stays_unsaved`.

### Typed text was cleared before the server took it

"Add note" and Lockdown "Send an update" cleared the box in the click handler, so a refusal lost the text. The appeal reply box was never cleared, so a reply for one member went out with the next decision on another.
*Avoid:* clear a text box in the success branch of its request, and clear a box that belongs to one item after that item's action worked.
