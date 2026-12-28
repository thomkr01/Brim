# Code did not know all ticket channels

When: Code asks if a channel belongs to a ticket, restores channels, or handles each message in one.
Do: Use `brim_core::sections::ticket_categories`. Return before the query when the server has no tickets there.
Why: Panels can have their own category.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tickets.

## Cases

### A backup load made the channels of closed tickets again.

A backup taken while a ticket was open still held its channel, and a load after the close made it again, empty, with nothing to close it. *Avoid:* a restore reads each image through `backups::Former::image`, which drops the channels of tickets that someone closed. Test: `a_restore_gives_a_former_staff_role_no_access`.

### A ticket lookup ran for every message in any category.

`ticket_here` queried `tickets` for every plain message in a channel with a parent, also on servers without panels. *Avoid:* return before the query when the channel is not in the ticket category and the server has no panels.

### The dashboard knew only the ticket category, not the panel categories.

Channel Setup (`fixed_by`, `own_access`), the Message Builder's create refusal, `embeds::bot_channel` and lockdown read only `tickets.category`, so a channel in a panel's own category could get its access reset or a bot post. *Avoid:* every check for "this holds ticket channels" uses `brim_core::sections::ticket_categories` (the dashboard's `tickets::categories`; raw config, so a panel that does not parse keeps its category). A full category (50 channels) made every panel ticket fail: `panel::open` counts the children first and goes on to the ticket category, else `reply.ticket.categories_full` and one owner DM a day (not `alert_owner`: that shares the attack alert slot). `dm::send_mail` does the same check, and asks the type before it makes the channel.
