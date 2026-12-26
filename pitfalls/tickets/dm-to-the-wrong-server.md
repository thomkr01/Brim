# A DM went past a server's rules or to the wrong server

When: A DM to the bot is carried into a server.
Do: Run that server's filters on it. Go straight on only when there is one possible server.
Why: A DM has no server of its own.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tickets.

## Cases

### "The last server used" sent DMs to the wrong server's staff.

With confirmation off, a DM ticket message went to the last server the user wrote to, so a message with files meant for another server landed in the wrong ticket. *Avoid:* a DM goes straight on only when the user shares exactly one ticket server with Brim; with several, they pick the server for each message (`tickets::dm`). `ticket_users.last_guild` is no longer read or written.

### A DM into the server skipped the server's protections.

Ticket DMs are relayed into a staff channel but were never read by automod, and new tickets opened during a raid or lockdown and without limit, so a raid could flood staff with scam links and slurs through the bot. Root cause: the filters hang off guild `MessageCreate`, and a DM has no guild.
*Avoid:* text that the bot carries into a server goes through that server's filters. `tickets::dm::filtered` runs the word (local list; Discord's AutoMod never sees a DM), scam, phishing and invite filters before a ticket opens or a message is relayed; new tickets wait during a raid or lock (`lockdown::raid_or_lock`, shared with auto-dehoist) and are capped at 3 per member and 20 per server per hour. A quarantined member opens a ticket only when given no reason (automatic quarantines, or staff with an empty reason), since tickets are then the only way they learn why; a staff quarantine with a reason gets a short refusal (`tickets::dm::quarantined_with_reason`, counting only cases since the current quarantine row began, so an old lifted case does not block): the staff intro says "Quarantined", and a quarantine DM without a reason says they can DM Brim while tickets are on (`reply::reach_staff`). Automatic quarantines (anti-nuke, rate limits, the Raider List, a rejoin) queue a `quarantine_dm` job (`reply::queue_quarantine_dm`), so the DM never holds back the containment or the revert, and queue none during a join or voice raid, for a bot, or for a join quarantine. The DM is also skipped during a lock or raid and is sent at most once per member per 24 h (a `quarantine_dm_cooldown` marker job), so a re-quarantine loop cannot spam a member. Not covered: shortener lookups and attachments.
