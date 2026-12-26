# The bot's name stood where the moderator belongs

When: You read the actor of a ban, case or audit entry, or act from the dashboard.
Do: When the actor is the bot, take the moderator from the case. Record the staff choice in the same transaction. A case without a member has `user_id = 0`.
Why: Brim acts for staff with its own account.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### A purge without a member was logged as a case against the moderator.

A purge of a channel and a slowmode stored the moderator as the case's `user_id`, because the case needs a number there. The mod log showed the moderator as Target, their case list and count held the purge, and they could not change their own purge case ("it is about you"). *Avoid:* a case without a member stores `user_id = 0` (the value a data deletion uses for "no person"); `cases::create` then logs no `target_id`. Every place that shows or filters a case's member uses the one rule in `brim_core::cases`: `target()` in code, `TARGET` and `HAS_TARGET` in SQL. They also cover older rows (`user_id = mod_id`; a self-target is refused, so that pair always means no target). Used in: the mod log (`Target: None`), `t!cases`, the report member view, the dashboard Cases list, case page, edit guard and case delete log, and the MCP `cases`, `case` and case edit preview. A dashboard staff action on such a case records no target. Other kinds with no member (lock, lockdown) open no case.

### For bans the bot makes on staff's behalf, the audit actor is the bot, so checks must use the case moderator.

A `t!ban` or dashboard ban uses the bot's token, so the audit entry names the bot, never the hacked moderator. Ban Sync's check (hold 60 s, drop if anti-nuke contained the actor) could never fire for staff commands.
*Avoid:* when the actor is the bot, take the moderator from the matching case (`cases.mod_id`, written by `apply_dm` within seconds) and check that person. With no case (automatic ban), stop only for a nuke case or the quarantine of someone whose permit can ban, kick or quarantine since the ban. Any quarantine at all is too wide: Join Gate and verification quarantine raiders on join, so raiders could switch sharing off by getting quarantined. Store the moderator with anything that acts later (`ban_sync_links.mod_id`). `antinuke::on_audit` skips the bot's own entries on purpose (`commands::gated` permit rate limit covers staff commands); `verify::deleted::on_audit` treats the bot as actor only for its own deletes.

### The Cases list failed with a server error when a server had a case without a member.

The list route read the member column (`cases::TARGET`) as a plain `String`. `TARGET` is NULL for a purge or slowmode case, so the decode failed and the whole page stayed empty. *Avoid:* read every column built from `cases::TARGET` as an `Option`, as the case page, the case guard and the MCP cases tool do. The test `records::tests::the_case_list_shows_a_case_without_a_member` lists a purge case next to a warn case and fails on the plain type.

### The dashboard acts as the bot.

A dashboard unban (accepted appeal, revert) uses the bot's token, so the audit entry names the bot. The Raider List read it as its own lift and did not record that staff let the user back in, so the next removal or join acted on them again. Same cause as "the audit actor is the bot".
*Avoid:* when the dashboard lifts something the bot may have done, record the staff choice in the same transaction (`brim_core::raiders::allow` in `appeals::accept_appeal` and `ops::revert`). On the bot side, take a bot-made unban's moderator from the newest unban case or action-log row by someone other than the bot in the last 5 minutes (`raiders::on_unban`). Ban Sync `on_unban` takes any actor on purpose; anti-nuke skips the bot's own entries; MCP has no unban tool.
