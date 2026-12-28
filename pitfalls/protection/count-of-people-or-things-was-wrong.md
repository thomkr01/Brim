# A counter counted the wrong people, things or time

When: You count messages, joins, mentions or members toward a limit, a crowd or a raid.
Do: Say who and what one count is: one share per member with a cap, own time of the event for a replay, only what applies to this member, and not what other systems already hold.
Why: The counter added everything that passed by.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, Auto Mod links, joins and verification.

## Cases

### "Require all" counted filters that could not apply to the joiner.

`gate()` counted the bot filters for a human and the account filters for a bot, so "require all" never matched. *Avoid:* each filter says if it applies to the joiner; "require all" counts only those.

### A join quarantine counted as a nuke target.

Verification's "quarantine on join" writes a quarantine row with no saved roles. The quarantine hold treated it like an anti-nuke quarantine, so an autorole bot giving a joiner its role was quarantined and lost its role permissions on every join.
*Avoid:* the hold undoes the role change on a join quarantine but punishes nobody. Code that reads `quarantines` must tell the two kinds apart, by the `on_join` column (next entry).
The same happened on a rejoin into a real quarantine: `requarantine_rejoin` put the quarantine back and the autorole bot's role, a second later, made the hold quarantine the bot. A bot's role change within 60 s of a rejoin's quarantine is undone without punishment (`note_rejoin`, in memory: after a restart the bot is punished as before, which fails safe); a human doing the same is still quarantined. The join branch also undid with `?`, so a Discord error skipped `guard_perms` for that entry and left the role on silently: `undo_role_change` tries once more after 2 s, then posts "Could not take back roles" in the anti-nuke log, and never punishes.
*Avoid:* a step whose failure must not stop the rest of an audit handler does not use `?`; retry or report it where it fails.

### A reply counted as a mention.

The mention filter counted the replied-to author, so a reply in a busy chat could trip mention spam. *Avoid:* count only the users written in the text (`pinged_users`).

### A short "gg" from seven members made a crowd.

Every short text's full heat went into the shared crowd pool, so seven members who each typed "gg" within about a second were all deleted, struck and timed out. *Avoid:* a text under 10 characters (after `cure` and the alphanumeric filter) with no link and no mention never joins a crowd pool (`Crowd::MIN_POOL_CHARS`); it still heats its author. Crowd defaults are unchanged.

### Discord's spammer flag never reached message heat.

The flag was read on member events only. *Avoid:* `spam_flag` also reads the author of MESSAGE_CREATE; the flag adds suspicious-account heat.

### Each new thread or forum post counted as a quiet channel.

The "inactive channel" check counted messages per channel id. A new thread has no messages, so the first posts there got the quiet-channel heat, even in a busy forum. *Avoid:* a thread counts the activity of its parent channel (`parent` from `channel_scope`).

### One member free of the mentions filter lifted the lockdown cap for all.

`MentionLock` applied the sender's `capped` flag to every member in the window, so one ping by a member on the Mentions whitelist let an earlier mass mention count in full and lock the server. *Avoid:* keep a per-member rule with each counted entry. Test: `mention_watch_and_panic`.

### One spammer's own heat made the next member who said the same short text a crowd member.

The crowd pool added every post's heat with no cap per member, and "tripped within the window" took any text. *Avoid:* cap each member's share of a crowd pool at half the max (as `ChannelHeat::shares`); only a long text or link joins a crowd that tripped in the window.

### Personal heat has no ceiling, so a pool can be filled by one member.

"Heat punishes one member at 100% first" was used to drop auto slowmode's member count. But `HeatState::apply` never caps: one 20-mention message is 315% alone, and the pool is fed before the punishment gates (grace window, automod whitelist, failed timeouts, strikes off). One member could slow a channel, or every channel. *Avoid:* a shared pool caps each member's share at max heat (`ChannelHeat.shares`), and its trigger is above one share (`SLOW_PCT` from 200). The pool starts over when max heat or decay changes, or old heat outweighs the new caps. Before relying on "X stops it first", check that X has a ceiling and runs before the thing it guards.

### Replayed voice audit entries counted at "now".

`voice_nuke::note` counted through `antinuke::count`, so moves made during a gateway gap landed in the live window. *Avoid:* `note` takes `replayed` and counts through `count_at` with `replay_age`, as the other cards do.

### The missed joins check ran some joins twice and mixed old joins into the live raid count.

Brim is seen up once a minute, so the old process handled joins after the last mark; past join times in the live detector counted with live joins far apart. *Avoid:* skip members with a Join Gate record or raid hit since the mark and members who hold a verification role; missed joins count in their own detector (`App::missed_raids`); the window ends at the server's GuildCreate, not the process start.
