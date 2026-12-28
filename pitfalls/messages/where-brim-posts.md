# Brim posted where it must not, or took a channel by its text

When: A feature posts in a channel that a person picked, or adopts a channel.
Do: Every sender calls `brim_core::post_here`. Adopt a channel by its stored id only. A stored id must be of the same server at use.
Why: The check stood in the save only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, Message Builder.

## Cases

### A form channel was taken over by its topic text.

Anyone who could set a topic could make Brim adopt their channel. *Avoid:* adopt a channel only by the id Brim stored; a topic is a label, never proof.

### A rule could not be switched off when its channel was gone

The On/Off switch saves through the route of an edit, and the schedule, trigger and sticky saves checked the channel (and the trigger's roles) also for a rule that was off. *Avoid:* check what a rule posts to only when it is saved as on. *Test:* `a_rule_is_switched_off_without_its_channel`.

### A stored id was trusted at use because it was checked at save.

Log channels, the appeal channel, the dashboard's Lockdown Update post, the verification channel (anti-nuke invite back, verification retry invite), ticket categories and verification roles were checked to be in the server only when saved. An id saved before those checks (or written by another path) could post one server's logs or appeal answers into another server, make an invite there, or count another server's role as safe. *Avoid:* every send, invite, parent or role grant that uses a stored id checks at use that the object is in the same server: bot logs through `events::send` (error, no owner DM); dashboard logs through `Discord::post_log_with` (`private_channel_of`, which like the bot also refuses a channel a main role can read); invites and verification roles against `guild_info`; categories by the fetched channel's `guild_id`. A role or channel missing from the server's lists is not used.

### Where Brim posts, records and dead buttons (messages, forms, feeds, tickets, appeals): Each sender had its own "may Brim post here" list.

- **Each sender had its own "may Brim post here" list.** Messages, feeds, forms, giveaways, reaction roles and ticket panels each refused a different set of Brim's own channels, so one of them could post in a log channel or the golden channel. *Avoid:* every sender calls `brim_core::post_here` (`refusal` with the DB check, or `own` for a list); a new Brim-owned channel goes there once.
