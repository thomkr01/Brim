# A ticket was closed or open in one place only

When: You change how a ticket opens or closes.
Do: Move its `status` step by step (`creating`, `open`, `closing`, `closed`). A close claims `closing` and queues `ticket_close_check` in one transaction before the delete. Set `closed` only after the channel is gone.
Why: Opening and closing are several steps.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tickets.

## Cases

### A failed "closing" notice stopped the close.

The notice was posted with `?` after the ticket was set to `closing`, so a channel that was gone or closed to Brim left the ticket there until the check job. A full log then also failed on the gone channel. *Avoid:* the notice only warns, and a gone channel means no transcript. *Check:* `a_close_goes_on_without_the_notice_or_the_channel` (tickets/staff.rs).

### A ticket was marked closed before its log and channel delete, and a half-opened one blocked the member.

`staff::close` set `closed_at` first, so a restart before the delete left a live channel that no longer counted as a ticket (no close, no relay), and a second close returned silently. `dm::create` took the number with `channel_id = NULL`; a restart before the channel was made left that row open forever, and the unique open-ticket index then refused every new ticket of that member in that server.
*Avoid:* tickets have a `status` (`creating`, `open`, `closing`, `closed`, migration 3930; no CHECK against `closed_at` yet, so an image rollback can still close). A close claims `open` → `closing` and queues `ticket_close_check` in the same transaction, treats a 404 on the channel delete as done, then sets `closed`; the check closes a ticket still `closing` whose channel is gone and opens any other one again (staff told). `on_channel_delete` leaves a `closing` ticket to its close. `claim_number` removes the member's own `creating` row older than 10 minutes; a create whose row was removed meanwhile deletes its channel. A member DM that finds its ticket channel gone (deleted while the bot was offline) closes that ticket and asks for the message again. `closeall` takes only `open` tickets. Not covered yet: a channel made just before a restart stays as an empty orphan (phase C).
