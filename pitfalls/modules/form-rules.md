# A form broke one of its own rules on a second way

When: You change forms: where they open, who may answer, their panel or their channel.
Do: Every way (panel, DM, website) asks `store::can_start`. A draft is used up once. Refuse settings that exclude each other. A flood becomes one line. Form buttons come before website buttons. Adopt a made channel by its stored id only.
Why: The first way held the checks.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A form open to banned people could be anonymous.

Anonymous answers store no user id, so the one-waiting-answer limit and the block list did not hold. *Avoid:* `Body::problem` refuses `outcasts` together with `anonymous`, roles on submit or a ticket for each answer.

### A form's button in its own channel kept the old name and link after a save.

The channel job posted the button only when none was recorded, and nothing edited it. *Avoid:* the job writes the form into its own recorded post each time it runs; a deleted post is left alone. Test: `a_saved_change_is_written_into_the_posted_button`.

### A made form channel could be left behind.

Discord made the channel, but the write of its id failed, or the form was deleted meanwhile, or the Overview Fix forgot the row: a retry made a second one and the first was never removed. *Avoid:* a made channel carries the topic `Brim form #<id>` and `form_channel::make` adopts a channel with that topic before it makes one; when the record finds no form row, the job removes the channel it just made. Never adopt or remove a channel by its name.

### Forms in DMs and on the website: A double press of Send in DMs could store two responses.

- **A double press of Send in DMs could store two responses.** Both presses read the DM draft before either one stored. The form row lock only put the two sends in a queue, and the draft delete did not check that it removed a row. *Avoid:* a DM send uses up its draft: `submit_in` refuses with `Already` when the draft delete removes no row (the transaction rolls back). The DM Send also answers Discord first (`DeferredUpdateMessage`), because the member read and the wait for a send slot can pass the 3 seconds. Test: `a_dm_draft_moves_once_and_one_dm_form_runs_per_member`.

### Many answers at once flooded the review channel.

One post for each response is fine for a few and wrong for hundreds. *Avoid:* above `SUMMARY_ABOVE` waiting posts one atomic claim (`take_backlog`) marks them all and one summary line is posted; the responses stay on the dashboard.

### The website member search skipped the form's rules.

`/api/form/{guild}/{form}/members` checked only that the person was in the server. A quarantined, timed-out or unverified member, a member the form's rules refuse, or anyone on a closed form could list member names with Brim's token. *Avoid:* every website route that reads Discord for a form runs the same checks as the page: `facts`, `store::can_start(.., Via::Web)`, then `outcast_block` for a quarantined person. A banned person counts as @everyone for the channel list (`perms_in` gets no member).

### Waiting applications stayed after the form changed its kind

A form changed to "Only collect" kept its open responses: the list counted them as waiting, and nothing could decide, withdraw or prune them.
*Avoid:* a change of kind moves the rows to a status that the new kind has, in the same transaction, and draws their posts again.
*Check:* `a_change_to_only_collect_ends_the_waiting_applications` (crates/core/src/forms/tests.rs).

### Website buttons could push form buttons off a panel.

`panel_message` cut the button list at 25 after it added a website button next to each form. A later "Website on" for many forms dropped the last form buttons without a warning. *Avoid:* form buttons come first; website buttons use only the room that is left.
