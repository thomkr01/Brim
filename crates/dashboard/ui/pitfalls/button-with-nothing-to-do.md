# A button showed although its action could do nothing

When: You add a button, or decide when it shows or is off.
Do: Show it only when its action can work, with the server's own limit and answer. A disabled button looks disabled. The answer shows where the person looks, also after a toast is gone.
Why: The button knew less than the server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### "Diff vs current" did nothing you could see (History)

The button wrote its answer into a `<pre>` at the bottom of the page, below 200 version rows, the layout versions and the AI reads. The answer was off screen, with no loading sign, and a failed history load was dropped without a message.

*Avoid:* the answer to a button goes where the person is looking: a dialog (as the settings import preview) with `<Working />` while it loads and an error line that states the cause. Never write a result into a block far from the button. Every load that can fail shows its error (`Err` is not dropped). History rows show the member's name (`records::learn_names` + `records::who`) with the ID beside it and the time in the viewer's local time.

### "Save" colour did nothing with a full list

The server keeps 20 saved colours, and the button stayed active with 20. *Avoid:* switch it off and say why. Test: none, it needs a browser.

### "Update now" showed when Brim was up to date

The Update page offered the update whenever Running and Newest were different commits. Running can be newer than Newest (Newest is cached for a minute, and images of a newer commit can be out before the list shows it), so each press restarted the bot and dashboard for nothing: "not the same" was read as "newer".
*Avoid:* ask GitHub's compare which is ahead (`update::newer`); offer the update only when Newest is ahead, and fall back to "not the same" only when GitHub cannot answer. The header's Update link has no "new version" mark, so nothing else compares the two.

### "Update now" showed when the newest build was unknown.

*Avoid:* a button shows only when its action can work; Update now needs a known newer build (the server refuses such a start too).

### A "+" let you add past the server's limit

"Add new action" (auto warn actions, max 5) and "Add snippet" (max 100) had no UI limit, so a sixth action was refused only at Save. Other lists copied the limit by hand (`100` messages, `7` schedules, `12` panels, `5` and `6` form fields), so a server change would leave the UI wrong.

*Avoid:* a "+" list takes its limit from the server: `/api/limits` (api.rs `limits`, from the constants the saves check) through `common::limit`, `room` and `<Count>`, or a `cap` the schema sends. Never type the number into the UI. A new limited list adds its key to `limits` and shows `<Count>` next to its "+"; an empty list shows `<Empty>` with a dashed "+ New ...".

### A "Set up" or "Create" button shows only when its action has something to make

Catch Channel hides "Set up channel" while the catch channel is set and exists in Discord; Logging hides "Create a channel per log type" while every log type has a channel (`GET /logging/setup` gives `todo`, from the same `log_gaps` the setup uses); a wizard card's action hides while its `done` channel exists. Tickets already did this. *Avoid:* a new set-up button follows the same rule.

### A disabled button looked like a live one

The base `button` rule had no `:disabled` look, so Save with no change, "Fix issues" with nothing to fix and every permit-locked button looked pressable; only a few page rules (`.vitem`, `.chrow`, the wizard arrows) faded theirs.

*Avoid:* `button:disabled` is at half opacity with a not-allowed cursor (the design system's `.tb-act:disabled`), except a button that shows `<Working />`. A page rule for a disabled button only adds to that.

### A refresh button must refresh what the person is looking at

The sidebar's "refresh server" button only fetched `/api/guilds` again; nothing visible changed and the open page never refetched. It was also a green pill set absolutely inside the server link (`<a><button>`), which is invalid HTML.

*Avoid:* a refresh control refetches the data on screen (main.rs `refresh`: the server list, then `page_tick` builds the open page anew) and asks first when a save bar (`main .bar`) shows unsaved edits. A failure shows in the toast. Never put a button inside a link: put it next to the link in a row (`.srv-row`). Check in the browser: after the tap, more `/api/` requests than the server list must go out, and the page content must load again.

### A warning closed before it could be read

Every toast, errors included, closed after a fixed 3 s (`TOAST_LIFE`). `Msg` had a `stay` flag, but nothing set it, so the rule "a refused save stays up" (see "A refused save vanished with the toast") was silently broken on every page.
*Avoid:* `msg.err` (errors and warnings) stays until clicked or replaced; an ok toast stays 3 s plus 50 ms per character past 60, and its strip runs as long. A warning about one item is also shown next to that item (the Sent log row keeps a copy's picture warning). The toast sits at the top so a stuck one never covers the Save bar on a phone.

### An action read only one of its two answers again

Withdraw on the appeal page read the list again but not the page state, so "Add to your appeal" stayed for an appeal that was gone. *Avoid:* after an action, read again every answer that it changes. Test: none, it needs a browser.

### Channel Setup could not move a channel on a phone

On a touch screen Channel Setup turns native drag off, and the ⋮ menu's "Move to category…" only selected the row and called `focus` on the category picker in the side panel one animation frame later. iOS Safari ignores `focus` that does not run inside the tap itself, and on a phone the panel sits under the whole list, so the tap did nothing visible. The Roles tab had no finger way to reorder at all.

*Avoid:* a menu item does its job itself; it never only moves focus to a control elsewhere. The ⋮ menu holds the category picker (`<select>` opens from the tap). A list with a selected row (Channel Setup channels and roles) uses `HoldDrag` (`common.rs`) for the finger: tap selects, a press held still for 0.4 s on the selected row lifts it, a finger that moves first scrolls. Its places carry `data-drop`. A menu on one of the last rows opens upwards (`.rowmenu.up`), or the push bar covers it.

### Panic Mode had a switch while Protection was off

While Protection was off, the Protection page drew a switch on Panic Mode, which has none: the off module answered "off" before the page asked whether the part has a switch. The press stored a key that nothing reads. *Avoid:* ask first whether the part has a switch (`flag` in `modules::part_on`). Test: `part_of_off_module_shows_off`.
