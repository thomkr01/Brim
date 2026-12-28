# A part of the page did not learn of a change

When: An action or an edit changes what another part of the page shows.
Do: Give the part a callback or a shared counter that makes it read again, or derive it from the value that changed. Drop state that belongs to the list read before.
Why: Each part read its data once, or only after its own actions.
Check: none, because a script cannot see which parts show the same data.
Seen: web app.

## Cases

### Edit in Discord left Channel Setup below on the old state

Save and Discard start a push, but only the card read again.
*Avoid:* the card counts up `channels::Pushed`, and the page below reads again.

### Lists and marks kept what was there before an action

A layout file load made a backup that the Backups list did not show. A deleted newest copy left the "Sent" mark. The lockdown check kept its old lines after its settings were saved. Revert kept the held actions of the member before. Test of the Sent mark: `a_dm_copy_is_deleted_in_the_channel_of_its_row`.
*Avoid:* the action tells the part, and the part reads again or drops its old state.

### The test line of a trigger kept its answer after the words changed

It asked again only when the test text changed.
*Avoid:* ask again on each change of every input of the answer.
