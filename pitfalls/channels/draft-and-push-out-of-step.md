# A draft, a page and a waiting push held different versions

When: You change how Channel Setup keeps a draft, a push or the live read, or add a Fix.
Do: Tag each stored read with its push mark. Read the draft again while a push waits and when it ends. Join payloads with `push_queue::merged`. Answer `Conflict` before any other check. Set `Item.clean` for a full access.
Why: A push changes the server while three places keep an older copy.
Check: `tools/push-lock-check.mjs` fails on a dashboard function that writes channel permissions outside the draft lock. The rest has no check, because each test covers one case.
Seen: Channel Setup and Auto Setup, panic mode and lockdown.

## Cases

### A Channel Setup push kept the overwrites a member made by hand.

The push only changes the overwrites a draft item names, so a channel made in Discord with its own overwrites kept them after the Save of Edit in Discord. *Avoid:* a draft that must set the whole access of a channel sets `Item.clean`, so `desired` starts from no overwrites (the Save and Discard drafts of `brim_core::discord_edit`).

### A page left open while a push ended sent an old draft back, for example a server icon that was sent already.

An edit sends the whole draft (`PUT channel-setup`) from the page's own copy. The bot clears a sent icon (and drops cancelled changes) in the stored draft, but a page loaded before that still held them, so its next edit put them back and the next push sent the icon again. *Avoid:* the page reads the draft again while a push waits or runs (every 2 s), when the push ends, and when the browser tab is shown or focused (`refresh` in `ui/src/channels.rs`). It never applies an answer when an edit is on its way or was sent after the read started (`seq`, `pending`). A page that was never open or shown during the push can still hold an old copy until it is shown again.

### A press that joined a waiting push dropped a mark of that push.

`push_queue::press` and `edited` build the job payload again from `by`, `also` and `twofa_at`. A key that only one kind of push has (`discord_edit`, the saver of Edit in Discord) was lost, and the bot then refused the saver below Owner. *Avoid:* build a joined payload with `push_queue::merged`, which keeps that key.

### A push that made roles read the quarantine role as above the bot.

The Roles tab renumbers every role after the draft, new ones included, but the safety check used Brim's live position, so with one new role the quarantine role right below the bot read as above it and every such push was refused. *Avoid:* check a renumbered role list with the bot position read from that same list (`roles::bot_top`), never `Live::bot_pos`.

### A push that shut staff out of one more channel saved the layout as correct.

The check after a push compared problems by id, and the staff check has one id for all its channels. *Avoid:* `after_push` also compares the shut channels. The test `a_push_that_shuts_staff_out_of_one_more_channel_is_not_saved`.

### A Tickets save refused "<id> is not a channel or role of this server" for an id the page had loaded.

The bot clears `tickets.category` when its category is deleted. A page loaded before that still held the old id, and `put_section` ran `check_ids` (id not in the stored config, not in the server) before the version check, so the stale page got a refusal instead of "reload". *Avoid:* `put_section` answers `Conflict` before any other check when `expected_version` is not the newest. Every section page goes through it, so no page can write an id the stored config dropped. A check that compares new with stored values runs only after the version is current.

### After a push, an edit could show the server as it was before the push.

An edit works on the stored Discord read (`ops::live_edit`). A read older than 20 s is renewed in the background. A background read that started before the push ended finished after it and stored the old server, so for about 20 s the page showed the old channels again (display only; Push reads fresh). With the bot running the push, the dashboard does not see the end at once. *Avoid:* each stored read keeps the push mark it was taken under (`push_mark`: the push job that took the draft, and whether it still runs). An edit uses a stored read only with the same mark. A read stores itself only when the mark did not change while it read. Tested in `draft_is_saved_discarded_and_pushed_only_when_safe`.

### Some Overview Fixes wrote overwrites while a push could run.

The quarantine role, @everyone and verification Fixes were not in `writes_overwrites`, so a waiting push did not pause and could write a channel from the state before the Fix. *Avoid:* a new Fix that writes an overwrite goes into that list. Test: `fixes_that_write_overwrites_hold_the_draft_lock`.

### The lockdown Fix wrote overwrites without the draft lock.

It has its own route on the Lockdown page, so the list of Fixes did not reach it. *Avoid:* a Fix with its own route takes the lock in the function both ways call (`lockdown::run_fixes`). Test: `a_fix_waits_for_the_channel_setup_lock`.
