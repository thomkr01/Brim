# A press did slow work or counted wrongly

When: You add a button that many members can press.
Do: One small write per press and no Discord call. A later sweep does the rest.
Why: It was tried by one person.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs.

## Cases

### A counted press is one write, never a call to Discord.

`msgmenu::toggle` inserts or deletes the member's row in `button_presses` in one statement. Count only on a copy that has a Sent log row (a copy from before the Sent log has none).

### Greying out, Show info, chains and counted presses (2026-11-30): A dead button must not be edited again and again.

**A dead button must not be edited again and again.** The grey-out pass (`msgdead::sweep_one`) finds actions on copies of the last 30 days whose target is gone and edits only the buttons of the newest 30 copies of each message. It writes `disabled: true` into that copy's Sent log body even when Discord refused the edit, so a copy Brim cannot edit is not tried again every 5 minutes. A staff "Edit message" puts the live message back and the next pass greys it again.
