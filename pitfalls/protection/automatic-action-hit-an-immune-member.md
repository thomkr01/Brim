# An automatic action hit an immune member or the bot itself

When: You add an automatic action against a member, or change who triggers one.
Do: Ask `is_immune` or `whitelisted` first, on every run and every retry, with the member's roles of this moment. The bot itself counts as immune. On purpose, auto-dehoist and the Join Gate Rename skip only the owner and Extra Owners.
Why: The level was read once, too early, or in one of the callers only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, joins and verification, restore and undo.

## Cases

### A crowd trip deleted the owner's post, and that post counted towards the crowd.

Every message went into `Crowd::on_text` before the immunity check, so the owner and two members posting one link made a crowd of three; `punish_crowd` deleted every post and only skipped the strike. *Avoid:* immune and `automod`-whitelisted authors never join a crowd (`crowd_exempt` in `check_message`, from the message's own member roles: a member fetch per message would queue behind the punishments in a raid; a failed lookup counts them in).

### A nuke run reverted and reported an immune actor, a late containment was silent, and each unread run kept its own guard job.

An Owner, Extra Owner or Trusted Admin reaches a nuke run only when a whitelist lookup failed, but a level read of Ok(true) still undid their work, opened a quarantine case and counted towards panic. `REPORTED` took "stopped" only from a run that reports, so a retry that contained the actor sent no log and left "left free" set, and a second nuke in the hour was not reported. Each live run queued its own `nuke_revert` job, and an unread error ended the run before later actions were reverted. *Avoid:* `nuke_run` reads the level once per run: immune ends the run with one log and no revert, case or panic count; unread reverts, opens no quarantine case (`UNREAD`), and fails at the end (`LevelUnread`) after the revert-only passes. A non-reporting run that stops the actor logs it and sets `mark_stopped`. A run takes over a pending `nuke_revert` job of the same actor. The case line says "not saved" or "none" instead of a case 0, and `quarantine_actor` sends its log when the case insert fails.

### An invite in a thread name punished an immune owner.

The words and links reasons asked `whitelisted`, which holds for immune levels. The invite reason looked only at the two channel whitelists, so a Trusted Admin lost the thread and got a timeout. *Avoid:* each reason of a filter asks `is_immune`, also the one with its own whitelist. Test: `a_trusted_admin_s_invite_thread_stays`.

### The bot's own rows were undone like anyone's.

`/revert actor:@Brim` lifted every quarantine the bot made, gave a nuking bot its managed role's Administrator back, and unbanned automatic bans.
*Avoid:* the bot counts as an immune target (Owner or Extra Owner with `include_owners`), and a revert of the bot's rows never runs Unquarantine or RolePerms (`antinuke::bot_contain_op`; the dashboard's Revert Center skips both and lists the bot as immune too).

### The join lock, join gate filters and raid punished an immune joiner, and a bot's adder was punished on an unread level.

None of these join steps asked the joiner's level, so an Extra Owner or Trusted Admin who rejoined during a join lock was removed; a failed adder lookup counted as "not immune". *Avoid:* `on_join` reads the level once from the join's own roles (`joiner_immune`, no member fetch per join). Immune: every punishing join step is skipped. Unread: nothing punishes now, `hold_back` queues the `raid_punish` retry for a kick, ban or timeout (it reads the level again), and the rest of the join still runs (verification holds them; never return early on an unread level). A bot is never immune, so it is not read. The bot adder uses the same rule. The Raider List (`exempt` with `?`) and the post-join username filter (`is_immune` with `?`) already refuse on an unread level.

### The post-join username filter punished immune staff.

Join Gate's username filter checks names again after join (the "POST join" switch) and called `punish` without a level check, so an Extra Owner or Trusted Admin with a word-list nickname could be kicked or banned. At join time nobody is staff yet, so the gap showed only after join.
*Avoid:* every automatic action against a member who is already in the server checks `is_immune` or `whitelisted` first. The one deliberate exception is auto-dehoist (and Join Gate's Rename through `dehoist::rename`): it skips only the owner and Extra Owners, so Trusted Admins and mods are renamed too.
Join Raid had the same gap: when a raid triggers, it punishes every joiner it flagged in the window, and an earlier joiner may have been made staff since. The loop skips immune ids other than the joiner. A failed lookup punished anyway, so a Discord error could ban a Trusted Admin: it queues the `raid_punish` retry, which checks immunity again and fails (so it runs again) while the lookup still fails. *Avoid:* when an immunity check fails, wait and check again; never read an error as "not immune" before a removal. Voice raid checks members flagged earlier in the window the same way, and disconnects a member whose check failed at once: only the punishment waits for the retry.
