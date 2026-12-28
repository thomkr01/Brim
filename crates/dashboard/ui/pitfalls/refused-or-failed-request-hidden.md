# A failed request showed nothing, or a wrong text

When: A page sends a request or calls a browser function that can fail.
Do: Every request has an error state with the server's own text. Await browser promises. A failed read is not "empty" and not "off", and takes nothing away. What asks by a timer asks again after a failure.
Why: Only the good answer had a branch.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, web app.

## Cases

### "Too many requests, slow down" hid a 2FA lockout

Every 429 said "too many requests, slow down": the per-session request limit, the 2FA lockout after 5 wrong codes, and the bot profile's 30 changes an hour. After a 2FA reset the owner could not know he was locked out, or for how long.
*Avoid (owner rule):* state the issue, not that "there is a problem". An error says which limit or check was hit and what the user can do (wait how long, what to change). `ApiError::TooMany` takes its message, so every new limit writes its own. Say no more than the user needs: the lockout and its length, never what an attacker could use (which code was close, the counter).

### A dead session, a failed load and level none showed false pages

- A session that ended while a page was open kept the signed-in shell (Cases: "login required" next to "No cases found.", no way back to sign-in).
- Six list pages set `loaded` after a failed load too, so empty text ("No cases found.", "No backups yet.", "No open tickets.") showed under the error as real data.
- A failed access answer showed a Viewer every page (counted as Owner).
- `/api/me` failing (500, no connection) showed a signed-in person the public front page. An access answer of 200 with no body left the skeleton. A signed-in member with no level got Home with "Open the wizard".
- Root cause: pages tested only with a live session and good answers.
- *Avoid:* `reply` sends a 401 on a signed-in page (CSRF set) to sign-in with `next`; logout and Secure my account call `signed_out()` first, so a late 401 does not sign the person in again. A list sets `loaded` only after a good load. Only "login required" from `/api/me` is the front page; other errors say so. An access answer counts only with its `guild`; a failed one fails closed (`failed`: no page, rank 0, a Try again card). Level `none` sees no page and no Home.

### A dropped browser promise hides a refusal

`let _ = clipboard.write_text(..)` dropped the promise: the button said "Copied!" when the browser refused, and the refusal was an uncaught page error (also for the Rescue Key, shown once).
*Avoid:* await browser promises with `JsFuture` and show the result. Use `copy_text` and `copy_label` in `common.rs` for copy buttons.

### A failed Auto Setup had no way on

The screen said "Fix that, then try again" and offered only Back. The first screen then offered 1-click setup, which drops the chosen settings.

*Avoid:* a screen that asks the person to try again has that button.

*Check:* search the page texts for "try again"; each one has a button beside it that does it.

### A failed poll while the dashboard restarts itself is expected.

*Avoid:* show the same page (text only), never a pose. A pose is a state of its own (empty, error, offline), not a loading flicker.

### A failed read took the open page away

The page reads the access of the person again after each save of access and after a new rescue key. When that one read failed, "Could not load your access" came in the place of the open page. The rescue key was on that page, and it is shown only once.

*Avoid:* a read that fails says nothing new. What an earlier answer opened stays until a new answer comes (`joining` in main.rs). Only a page that has no answer yet shows the error. A page with its data in one signal calls `common::read_failed` for this.

*Check:* the UI test `a_failed_read_again_keeps_the_open_page` and the part "a rescue key and a lost connection" of `tests/e2e/setup.js`.

### A failed save hid the Save bar

The settings form and Permits set `orig` to the edited values before the request. On refusal (conflict, bad value, 2FA needed) the "Changes detected!" bar vanished, the fields kept the edit, and a later save of another section never sent it. After the 2FA code there was no button to press again.
*Avoid:* set the saved state (`orig`) only from a good server answer, per section when several are saved one after another (embeds.rs does this). A `saving` signal disables Save while a request runs, so a double click does not send the same version twice.

### A failed second request hid that the first one worked

"Save and post" saved the panel, then the post failed. The list and the unsaved state still showed the old panel, and a new panel was made twice. *Avoid:* store and read again what the first request saved before you send the second. Test: none, it needs a browser.

### A page built on a config it did not have

After an action, the settings form set the new version before reading the new config, so a failed read left old values with the new version and the next save passed the conflict check and overwrote the action. A failed first load showed defaults as if stored. Overview turned a failed `/config` into `{"config": {}}` and showed every system off.
*Avoid:* set a version together with the config it belongs to. A page whose config did not load says so and offers no Save or switches (locked) until a reload.

### A request with no error branch left its loading line forever

(Home Overview card on a failed score). *Avoid:* every loading state needs an error state.

### A second login broke the tabs that were open

A login makes a new session with a new CSRF token. A tab that was already open kept the old one, so each save there failed with a refusal that only a reload could cure, and the reload lost what was typed.

*Avoid:* the token has one owner, `common::send`. When a request is refused for its token, it reads `/api/me` once. For the same person it takes the new token and sends again; for another person the page loads anew. No other code reads or sets the token.

*Check:* `tests/e2e/setup.js`, part "below Trusted Admin": the person signs in again in a second tab, and the first one still saves.

### A server error toast said only "internal error"

The toast gave no way to find the cause in the log. The server now sends "Server error, code XXXXXXXX. The cause is in the dashboard log." (or a recognised cause's plain text plus " (code XXXXXXXX)") and logs the cause under `error_id=XXXXXXXX` (see "A server error said only 'internal error'"). `run_act` closes a refused action's toast by itself after about 3 s, which hid the code.

*Avoid:* show the server's error text as it is; never replace it with a fixed text. `run` keeps any toast that starts with "Server error, code " or ends with " (code XXXXXXXX)" until clicked. If the server text changes, change that check too.

### Errors that hid the cause

`reply` showed "request failed" for every answer without our JSON error (413 for a large import, proxy 502 during an update) and the raw `JsError` for a network error. A failed emoji list showed "This server has no emojis of its own." and was cached; a failed `/schema` left search with page names only, silently; the raw JSON editor dropped the parser's line and column; a number box ignored non-number text.
*Avoid:* an error names the actual issue: status and text when the body is not ours, "Could not reach the dashboard server" for a send error, the parser's message. Show a failed list as failed and ask again next time, never as empty.

### Module and part switches lied after a failed reload and on an off module

- After a good save the switch read the config again and ignored a failed read: old state kept, toast said "Saved!".
- A part of an off module (Join Gate while Server Joins is off) showed ON and asked "Turn Join Gate off?", but nothing ran. An Editor got an enabled part switch there and every click was refused, because turning the module on needs a Trusted Admin with 2FA.
- At 375 px a part card held icon, text, switch and chevron; the title wrapped in an 80 px column and the chevron left the card.
- Root cause: switches tested only on the good path, as Owner, at desktop width.
- *Avoid:* a control that reads the state again after a save reports a failed read as an error. A part switch shows what runs (`part_on` reads the module too), and its `may` asks for every bar the server checks for that write. Measure a card row that adds a control at 375 px.

### One failed request ended the reading again

While a setup runs, the Overview reads the score again every 20 seconds. The timer was set only after a good answer, so one failed request left "Setup is running" on the page for ever.

*Avoid:* what asks again by a timer sets the timer in the failed case too.

*Check:* the `Err` arm of the score in `pages.rs` sets `stale` while `setup_runs`.

### The reload after an action removed its message

Appeals said "Sent to the bot" and then loaded the list, and a good load cleared the message at once. It came back in the lists of records.rs, on Statistics and on Discord Rules. *Avoid:* a good read calls `Msg::clear_error`, which takes an error away and leaves what an action said. Test: `a_read_of_the_list_keeps_what_an_action_said`.

### The Staff role popup said "0 members" after a failed count

A failed read became an empty answer, and the question to turn the role off stated wrong facts. *Avoid:* no `unwrap_or_default` on an answer that a text states. Test: none, it needs a browser.
