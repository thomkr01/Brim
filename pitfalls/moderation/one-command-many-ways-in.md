# A rule or setting held at one way into a command only

When: You add a gate, setting, limit or module switch for commands.
Do: Put it where prefix, slash, menu and button come together (`cmdcfg`, `commands::gated`). Permit check first, then lookups. The Moderation switch stops them all but the safety ones.
Why: Each way in has its own code.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, moderation, permits, tickets.

## Cases

### A command word can mean two commands, so a reply frame found by word alone hit the wrong one.

`r` is unquarantine for moderators and reply in a ticket; `c` is purge and close. Ticket aliases are not in `general::CMDS`, so the lookup fell to the moderation aliases and a ticket error was framed as `cmd.purge`. *Avoid:* `reply::command_key` takes the sender's family (`mod_first`): moderation senders use `prefix::alias`, ticket senders `ticket_alias`, general senders `general::lookup`; a test holds `r`/`c` for both. A frame goes on the first embed only. A reply over 5500 characters in total is sent as built (Discord counts all embeds together). A result that edits an earlier message (lock) must be framed too. Confirm questions stay unframed, so a frame without `{text}` cannot hide what is being confirmed. Check every `create_message`/`update_response` that answers a command.

### A listed prefix command reached no dispatcher.

`security` had its catalog row and its answer, but not its name in the list of `general::try_run`, so `t!security` did nothing. *Avoid:* add the name to `ANSWERED`. Test: `every_listed_prefix_command_is_reached`.

### A member without a permit could make the bot search for and answer hundreds of names.

`commands::run` looked up each name and replied per miss before any permit check, and automod waits for that loop. *Avoid:* check the invoker's permit perm before any lookup, look up at most `MAX_NAMES` (10) names, give the missed names one reply.

### A message menu purge skipped "Use slash commands" and Confirm.

`slash::run` sent message context menus to `reports::message_menu`, which called `modcmds::run` before the `use_slash` check and without `ask`. *Avoid:* a menu builds the same `Cmd` as its slash command (`Cmd::Ext`) and takes the same path; only user menus skip Confirm.

### A per-command setting must hold at every way into the command.

Ways in: prefix form with aliases (some only in `prefix::alias`, such as `slock`), short ticket words (`r`, `c`, `s`), a slash form whose subcommand can be another command (`/ban remove` is unban; the Commands page listed it under ban, so unban had no slash form), right-click entries (Kick, "Purge 100 From Here"). A gate on one of them lets "who may use it" or "off" be passed through another. *Avoid:* `cmdcfg::prefix` (in `events`, before every prefix handler) and `cmdcfg::slash` (in `slash::handle`, before `run`) resolve every word and menu to its catalog command with `cmdcfg::canonical`; a new way into a command goes through one of the two. The gate only refuses; the command's own permit check still runs after it. Safety commands (`core::cmdcfg::SAFETY`) ignore off, narrowing and cooldown at save (`problem`) and at read (`of`), so a rollback or import cannot lock staff out. A server alias never replaces a built-in word (`cmdcfg::RESERVED`, which holds every word `commands::KNOWN` dispatches; `verifysetup` is in no catalog row). A sibling word that runs another command (`hackban`, `warns`, `cases modify`, `info -server`) also answers to that command's settings (`cmdcfg::also`). A button that runs a command (Warn, Timeout, Kick, Ban on a report; Ban, Kick, Quarantine on a Raider List alert; the undo buttons under a case) calls `cmdcfg::button`. `whitelist` in a ticket is unblock. A new word, sub-form or button that runs a command gets a row in one of these. The cooldown map stops taking entries when full of running cooldowns, so members without a permit cannot grow it.

### A warn that reached a ban passed a narrowed or turned off `ban`.

The warn-point punishment checked the permit and the rate limit, not the server's command settings. *Avoid:* every stand-in for a typed command calls `cmdcfg::button` first. Test: `a_warn_point_ban_follows_the_command_settings`.

### A warn-point ban was not a normal ban, and cooldowns were lost at a restart.

`commands::apply_warn_actions` banned with no purge days and no appeal link in the DM. Command cooldowns lived in a memory map (`App::cmd_waits`). A quarantine of a bot kicked it when the quarantine failed, with only the quarantine permit. A reason of any length went into `cases`, so a case list could pass Discord's limits. *Avoid:* an automatic punishment takes the same settings as a typed one (purge days, appeal note). A cooldown end is a row in `command_cooldowns` (migration 4285; `cmdcfg::wait` is one statement). The kick of a bot needs the kick permit (`antinuke::contain_by_staff`). `cases::create` cuts a reason to `CASE_TEXT_MAX`.

The golden channel notice never changed after it was posted, so a count in it would go stale. Root cause: `catch::post_notice` only pinned a notice that was already there. *Avoid:* the notice is edited in place (`post_notice`, also from job `catch_notice`), never posted twice. A catch queues the job with `enqueue_once` and a 30 second delay, so a raid is one edit, and the ban never waits. The job waits while Brim protects the server (`WAIT_FOR_PROTECTION`). The count comes from `brim_core::stats::caught_total`, the same function as the dashboard's "Caught". The test `warning_default_is_the_old_text` fails when the default text changes.

### Any moderator could purge a log channel.

`purge` needs only a timeout, kick or ban permit and ran in any channel, so staff could erase the logs of what they did.
*Avoid:* every purge entry (prefix, slash, context menu, report button) goes through the `ModCmd::Purge` arm, which refuses a channel in `GuildCfg::log_channels` (logging routes, appeals channel, ticket log) for everyone, Owner included.
- A deleted log channel is made again by `protected::log_channel_deleted` and the deleter logged; `forget_log_channel` runs only when no new one was made. The copy takes the newest backup's overwrites (not the deleted channel's: a nuker's grant would return, a deleted role makes Discord refuse), drops gone roles and members, and is locked.
- `backup::recreate` skips a channel with a copy (`protected::copy_of`) and moves the copy into the made-again category (else the anti-nuke revert makes a second channel). A copy whose config swap changed nothing (a restore came first) is deleted. `/appeals/channel` must be in `KEEP_FIELDS`, or a restore deletes the appeals channel. The revert waits on a pending marker while a copy is being made.
- Messages deleted by hand in a log channel are reported (`protected::on_audit`). Discord cannot stop the server owner or an Administrator, and folds later deletes by one person into the first audit entry. The deleter lookup skips the bot's own entries (else it finds the bot's relock first). The report Delete button refuses a reported log message.
- Log channels are locked (`security::LOG_LOCK`, `lock_overwrites`): @everyone is denied Manage Messages and Manage Channels there (that takes a role's grant away in the channel) and only Brim's member overwrite allows them. The bot's allow goes first and counts on its own (else the bot locks itself out). The bot relocks on every ChannelUpdate and at GuildCreate (`protected::lock`, `lock_all`). Overview flags an unlocked one with a Lock fix; Auto Setup makes log categories and #ticket-logs locked; Channel Setup pushes a changed log channel locked. A restore or revert that makes a log channel from an unlocked image has no event to lock it: `protected::lock_guild` runs after both. Each relock PUT fires a ChannelUpdate that relocked from a stale payload: lock one at a time, read from the live channel. Every flip sends an owner DM (one per channel per 10 minutes).
- Known limit: a holder of Manage Roles (only Owner/EO/TA) can remove the @everyone deny and act in the second before the bot relocks. Denying Manage Roles too was left out: the bot would need that allow itself, which Discord may refuse.

### Prefix commands read members before the permit check, and had no limit.

A member with no permit could make Brim look up many members by naming them, and quarantine, purge, slowmode and warn had no default rate limit. *Avoid:* the permit check comes first (`from_prefix`), a command takes at most 25 targets (`MAX_TARGETS`), and `default_limit` gives each destructive command a limit.

### Seeing a ticket channel was enough to talk as staff, and any Viewer could read transcripts.

A plain message in a ticket channel was relayed to the member by DM before any permit check (only the command branch checked), so anyone a wrong overwrite let into the channel could DM the member as staff. The transcript route needed only Viewer and served any bot file named `ticket_log_` in any channel of the server. *Avoid:* every relay path checks the same live rule (`tickets::commands::allowed`: a Manage Tickets permit; admin commands Owner/EO/TA). Access roles are removed (permits only): any holder of a plain Discord role got ticket staff power, and nothing guarded who gave that role. The default Admins and Moderators permits get Manage Tickets (Auto Setup, migration 3931). The transcript route needs `api::staff(.., &["tickets"])`, a channel the server's config ever named as its ticket log, a `cdn.discordapp.com` URL before and after redirects, and at most 25 MB, also while reading. Limit: config history keeps 200 versions, so a log channel older than that is refused until transcripts are recorded per ticket (phase B).

### The Moderation switch forced each moderation command off.

That also blocked the Raider List alert buttons (Server Joins) and the commands that lift an Anti Nuke or Auto Mod punishment (unban, untimeout, unwarn, the Undo buttons). *Avoid:* the Moderation switch is one check in the command gates (`cmdcfg::module_off`), with a kept list (`KEPT` plus `SAFETY`). A button of another module uses `cmdcfg::button_settings`, which skips that check.

### The report Delete button skipped immunity, and chat showed settings panels to every permit.

`reports::act` deleted the reported message of an Owner, TA or any permit holder, while `purge` of one member refuses them; every failure said "it may be gone". `settings::try_run` showed `Op::Show` panels (for example the anti-nuke caps) to anyone with a permit, while the dashboard needs `dashboard_view`. *Avoid:* a second way to do the same thing runs the same check as the main way: the Delete button runs `permits::check` on the author and maps errors with `http_err::gone_any` and `why`; a settings panel needs Dashboard Access or Dashboard Edit, as the dashboard does.

### The slash form of the general commands skipped two gates.

`general::slash` checked only the permit, so `/about`, `/info`, `/invites` and the rest answered with "Use slash commands" off and had no cooldown for members without a permit, unlike the prefix form and the moderation slash commands.
*Avoid:* when a command has a prefix and a slash entry, give both the same gates (`use_slash` with the Owner/Extra Owner exception, `App::cooled_down` for no permit). Moderation slash already checks `use_slash`; tickets have their own staff gate.

### The warn threshold action went past the permits of the warner.

`apply_warn_actions` took the threshold action (kick, ban) for any warn, also when the warner had no permit for that action. *Avoid:* the actor's level must have the action and pass `gated()`; Auto Mod warns pass `None`.

### Ticket commands skipped the gates every other command has.

`tickets::on_message` runs before `commands::ignored`, and answered "no access" with no cooldown to quarantined members, in voice-channel chats and with "Ignore Permit 1 Commands" on. Its admin commands were listed as Manage Tickets in `t!commands`, `-h` and the dashboard, but need Owner, Extra Owner or Trusted Admin. Ticket DM and panel answers of Owner, EO and TA also went through the word and invite filters. *Avoid:* a command path of its own repeats `commands::ignored`, `ignore_no_permit` and `cooled_down`; the help table names the real bar (`"immune"` in `general::CMDS`, `access::command` on the dashboard) and the refusal names it too; a filter on member text skips immune levels (`dm::bypasses`, a failed lookup filters).
