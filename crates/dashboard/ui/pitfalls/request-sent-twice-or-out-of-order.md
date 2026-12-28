# A press sent a request twice, or an old answer won

When: A button or an edit sends a request.
Do: Wrap it in `common::guard(busy, fut)`. One request at a time; later edits wait. Each answer that sets page data checks that it is still the newest. A press never waits for a read of the page.
Why: Two requests can run, and they can end in any order.
Check: the tests in `crates/dashboard/ui/src/inflight.rs`: two equal requests that run together are one. The order of different edits has no check, because each page decides what waits.
Seen: web app.

## Cases

### "Load" of a layout file could be pressed again

The button was off by `busy`, but the load request did not set it. *Avoid:* wrap every request of a button in `common::guard`. Test: none, it needs a browser.

### A button that sends a request twice on a double click

A button whose handler starts a request (a queued job, a post, a key, a token) but never goes busy. A confirm dialog does not help: it runs its action once, but the first button is pressable again at once and opens it again. Found in recovery.rs, pages.rs, tickets.rs, lockdown.rs, secure.rs, main.rs (history), layout.rs, embeds.rs (Make channel), records.rs, mcp.rs, raiders.rs, appeals.rs, datareq.rs. Server side (not fixed): the handlers are not idempotent; a repeat queues a second backup or load, mints a second Rescue Key (the first is dead), posts a second ticket panel or makes a second MCP token. Purge, Secure my account and the decisions stop themselves on the second try. Only a script or a second tab can send the repeat now.

*Avoid:* wrap the request in `guard(busy, fut)` (common.rs; sets `busy` at once, clears it when the request answers, also on a refusal or a 2FA prompt so the retry can click again), then `disabled=busy` and `busy_label(..)` on the button. A list row uses a signal made in its own closure (or a `(id, key)` pair for the row's several buttons). A queued bot job (`recovery.rs queued`) keeps `busy` on until its reload, so the same job is not queued twice before the bot has taken it. A new button that starts a request needs `disabled=busy`; click it twice fast in the browser and count the requests.

### A double click posted twice

Send and Edit message started a request on every click, so a quick double click posted two copies. A row without an id would also have turned "Edit message" into a Send, since 0 meant "new copy".
*Avoid:* a button that posts to Discord waits while its request runs (a `busy` signal), and a missing id disables the action instead of falling back to a value with another meaning.

### A double press on a page with no pending state ran the action twice

Duplicate, Save as template, delete and some other buttons had no pending state, so a double press sent two requests.
*Avoid:* every request goes through `common::api_quiet`, where `inflight::once` gives the second press the answer of the first. `inflight::newest` gives an older read of the same address the newer answer. A button still needs its pending state, so that the person sees that something runs. A POST that only asks (`inflight::asks`: check, preview, try) is not joined: a press waited for the older check that hung, and got its old answer.
*Check:* the tests in `crates/dashboard/ui/src/inflight.rs`.

### A page did not see work that another tab started

The setup page read the run only while it knew of one. A second tab stayed on its steps while the first tab ran the setup, and an answer sent before the start could put the page back to "no run".

*Avoid:* a page that shows shared work asks slowly also while it knows of none. A start makes every answer that was asked for before it old (`turn` in setup.rs), and only one question is on its way at a time.

*Check:* the part "a second tab" of `tests/e2e/setup.js`.

### A press did nothing while the page read by itself

The setup page asks every 10 seconds if a block is gone. One flag stopped a second question while one was on its way. It stopped the press on "1-click setup" too, with no sign on the page.

*Avoid:* a press never waits for a read that the page started by itself. The press sends its own question, and the answer to the older one counts for nothing (`look` in setup.rs).

*Check:* the part "a press while the page checks by itself" of `tests/e2e/setup.js`.

### A request that is sent twice, and a list that fails to load shows as empty.

Buttons with no busy flag (Lockdown Lock and Unlock, Add note, the Appeals blacklist) sent twice on a double click; a failed load of names or permits left empty pickers with no message.
*Avoid:* a button that posts uses `common::guard(busy, fut)` with `disabled=busy`; a load that can fail shows its error (`msg.err`) and never an empty list.

### A second layout change undid the first

Each Hide, Move or Add back built the new layout from the one on the page, which changed only after the save and two reads. *Avoid:* set the saved value on the page as soon as the save is good, and turn the buttons off while it runs.

### A second switch undid the first

The Channel Setup panel and grid are drawn from the last answer, and each switch computed its new value from what it was drawn with. A second press before the answer saved the old value again. *Avoid:* compute inside the edit, from the draft, with the drawn value as the fallback (`latest` in channels.rs). *Check:* the test `a_second_press_before_the_answer_keeps_the_first`.

### A slow action needs a pending state: A slow button showed nothing for 2-3 s

- **A slow button showed nothing for 2-3 s** (`update.rs`, the server asks GitHub first). *Avoid:* use `busy_label`; set busy before the request so the button shows the working sign and is disabled from the click. Clear it on a refusal (a 2FA retry can click); keep it until the next answer shows the queued run.

### Older answers overwrote newer ones

Record lists (`records::fetch`), appeals, the members search, the trigger "Try a message" box (a POST per key), the schedule "Next:" preview, and the sticky, trigger and schedule lists of a message wrote whatever answer came last, showing old rows under a new filter or message.
*Avoid:* every request whose answer sets page data checks after the await that it is still the newest: a sequence number (`StoredValue`, or `fetch`'s per-list counter) or the id it was asked for (`embed`). A request per key waits 300 ms after the last key (as `CaptchaPreview`).

### Overlapping saves stored an older draft

Channel Setup sent a PUT per edit. Two in flight could arrive in either order, so the older draft could be stored. The refused-save path set the page from a follow-up GET without checking it was the newest request; an edit before the first GET answered built on an empty draft and replaced the stored one.
*Avoid:* a page that saves on every edit keeps one request in flight: later edits change only the local copy and mark it dirty, and the reply sends the newest copy if it differs. Every reply that sets page data after an await checks its sequence number with `try_get_value` (see "Reading a signal after its page is gone"). Actions that need the saved state (Push, Discard) are disabled while a request is pending, and editing waits until the first load is in.

### Save of a graph during a Hide or Move undid it

The other layout buttons were off while a save ran, the Save of the form was not. *Avoid:* every control that builds on the same stored value is off while it is saved. Test: none, it needs a browser.

### The Discord AutoMod buttons stayed live while their requests ran

Activate all, Delete and "Migrate words" could be pressed again before the answer came. *Avoid:* switch off the buttons that send while a run goes. Test: none, it needs a browser.
