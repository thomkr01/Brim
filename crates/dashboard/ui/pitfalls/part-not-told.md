# A part of the page did not learn of a change

When: An action or an edit changes what another part of the page shows.
Do: Give the part a callback or a shared counter that makes it read again, or derive it from the value that changed. Drop state that belongs to the list read before.
Why: Each part read its data once, or only after its own actions.
Check: tools/ui-answers.mjs for a write that reads again only after a good answer. For the rest none, because a script cannot see which parts show the same data.
Seen: web app.

## Cases

### "Make new secret" left the old refusal on the feed's row

The page read the list again only when the press failed. A new secret clears the refusal on the server, so the row still asked for a new secret, and a second press breaks the one that was just pasted.
*Avoid:* a press reads the list again after every answer, a good one too.

### A refused action left the page on the old state

The server refuses an action when the thing changed meanwhile ("This response was decided already."). Only the good answer read again, so the row kept the same button and each press was refused.
*Avoid:* read after a refusal too: `common::or_read` around the write, or `msg.refused(e)` and the read in the error arm. `refused` keeps the message when the read is good. A read after a refusal keeps what the person typed. Check: `tools/ui-answers.mjs`.

### A save that made channels did not read them back

Turning Tickets or Temporary voice on in the form made their channels, but the form and the menu kept what was sent. The next save stored the empty values over them and made the channels again. A part turned on in an off module left the module shown as off. *Avoid:* the save answers `changed` (each section that was stored in another way than sent), and every copy takes it in with `modules::apply_save`. Tests: `a_save_answers_what_it_stored_that_the_page_did_not_send`, `a_save_takes_in_what_the_server_stored_in_another_way`.

### An editor stayed open after its own row was deleted

Delete on the row of an open schedule, trigger, sticky, Discord AutoMod rule or own graph took the row and left the editor with its values. The "Load backup" preview stayed with "Apply" after its backup was deleted. The next Save was refused, or for a graph said "Saved." and saved nothing. Leaving asked about edits of a thing that was gone.
*Avoid:* a good delete closes the editor of the deleted id. Test: none, it needs a browser.

### An old refusal stayed after the next write worked

A refused add, send or switch left its red message, and the next good action said nothing about it, so it read as that action's answer. Each page had to call `msg.clear()` itself, and many did not. *Avoid:* nothing to do in a page. `common::api` and `api_file` take away the refusals of earlier writes when a request that changes something starts (`write_starts`). Send a question as a POST under a path that says so (`/preview`, `/try`, `/check`, `/batch`), and a write that the page sends by itself with `api_quiet`. Test: `a_new_write_takes_the_old_refusal_away`.

### Edit in Discord left Channel Setup below on the old state

Save and Discard start a push, but only the card read again.
*Avoid:* the card counts up `channels::Pushed`, and the page below reads again.

### Lists and marks kept what was there before an action

A layout file load made a backup that the Backups list did not show. A deleted newest copy left the "Sent" mark. The lockdown check kept its old lines after its settings were saved. Revert kept the held actions of the member before. Test of the Sent mark: `a_dm_copy_is_deleted_in_the_channel_of_its_row`.
*Avoid:* the action tells the part, and the part reads again or drops its old state.

### The test line of a trigger kept its answer after the words changed

It asked again only when the test text changed.
*Avoid:* ask again on each change of every input of the answer.
