# A restart or a lost connection lost state

When: You keep a count, a timer, a cache or a plan in memory.
Do: Seed it at start (`GuildCreate`, `antinuke::seed_windows`) or keep it in a table. After a lost session run `audit_catchup`. An idle time is read from Discord. Listeners start again in a loop.
Why: Memory is empty after a start, and events of the pause are gone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs, login and MCP.

## Cases

### A claim job sorted by join times that a restart emptied.

The owner of a temporary channel left (a claim job was due), Brim restarted, and the owner joined again while it was down. No event cleared the claim, the join times were empty, so the sort fell back to user ids and a member with a lower id got the channel while the owner sat in it. *Avoid:* ask the live state first (is the owner inside?) before anything that kept state decides, and settle it in the restart pass too. Test `temp_voice::tests::an_owner_back_inside_after_a_restart_keeps_the_channel`.

### A due job ran before the voice states were read.

The scheduler claims due jobs at once after a start, but the voice states come with each server's `GuildCreate`. An empty temporary channel job deleted a channel with its owner inside. *Avoid:* a job that reads who is in voice waits while `Logger::knows_voice` is false, with no counted try and a time limit (`scheduler::dispatch`). Test: `a_job_waits_for_the_voice_states_after_a_restart`.

### A lost gateway session lost its audit entries.

Discord replays missed events only on a resume. After a new session (`Ready`) the audit entries made in the gap never arrived, so a nuke during a reconnect was never counted. *Avoid:* `audit_catchup::saw_audit` keeps the newest audit id per guild; `on_ready` runs anti-nuke on the entries after it (`catch_up_audit`). The last handled id is saved in `audit_seen`, loaded before the gateway (`load_audit_seen`), so the first `Ready` after a restart reads entries made while the bot was down too.
A replay is not a live event:
(1) A replayed entry counts at its own time (snowflake), never now (`antinuke::replay_age`, `AntiNuke::on_actions_at`, `action_log.created_at` backdated, no heat); older than the hour window it is not counted; a burst in the gap still trips.
(2) No gateway event, so its category comes from the channel or the latest backup (`replayed_parent`); a ticket made and closed in the gap is counted.
(3) Take the start point in the gateway loop before the `Ready` task is spawned (`note_ready`); a second `Ready` keeps the older start; take the floor before `on_ready`'s first await.
(4) Live and catch-up bring the same entries: `saw_audit` returns whether an entry is new (last 1000 ids per guild); both run anti-nuke only then. The dedupe ring (2500) must exceed a whole catch-up plus the live entries meanwhile.
(5) Page back with `before` (newest first) up to 1000 entries; past that, or when every retry fails, the Anti Nuke log says the gap was not checked (the gap is unpinned).
(6) Batch the `audit_seen` write every 2 s (`done_audit`, `flush_audit`): an UPSERT on one row per guild in the event path serialised a nuke's entries on its row lock.
(7) "Replayed" is a flag from the catch-up (`antinuke::on_replayed`), never inferred from the host clock (a clock an hour fast made live entries too old to count).
(8) A replayed entry re-judges every window that holds it, with the live entries already counted after it (`on_actions_at`): a nuke split across a reconnect tripped nothing.
(9) Past the hour window an entry is still logged with `counted` 0 (revertable); the Anti Nuke log says how many were not counted.
(10) The saved id never passes an entry still being handled (`audit_inflight`, left when its `InFlight` guard drops, also on panic; a 30 min expiry only bounds a leak) or a gap whose catch-up has not succeeded (`audit_pinned`); `action_log.audit_id` lets a catch-up skip entries counted before a crash lost the batched id.
(11) Record every handled entry in `audit_handled` (tripwires, lock set-backs, voice and exempt entries too; not when anti-nuke is off or for the bot's own entries; pruned after a day); a catch-up skips them and every `action_log.audit_id`: replaying a tripwire entry from before a restart took back a role an Owner had since re-granted.
(12) Replayed tripwire entries have no age limit, on purpose: `guard_perms`, `guard_permit_roles` and the holds judge a grant still in force, so an old one is undone and punished like a new one; only counting has the hour window.

### A restart reset every limit window.

Anti-nuke's per-minute/hour windows, the permit command limits and the heat panic list lived only in memory, and a restart can be forced: a nuker at 4/5 bans who crashed the bot started again at 0. Root cause: the counted actions were in `action_log`, but nothing read them back.
*Avoid:* a limit that protects against an attacker is rebuilt at startup before the gateway (`antinuke::seed_windows`): anti-nuke from `action_log` rows of the last hour (`counted` holds how many actions a row adds: a merged voice entry its growth, a second inverse row 0), command limits from `command_uses`, heat panic from `heat_panic`. Both new tables are pruned hourly in `data_purge::purge_left`. Personal heat (above) and Join Raid stay in memory on purpose.

### An idle timer fed only by gateway events counts the bot's downtime as quiet.

`last_activity_at` is set when the bot sees a message; Discord does not replay messages sent while the bot was offline. The first sweep after a restart would close a ticket the member wrote in an hour ago.
*Avoid:* before an idle action, read the channel's `last_message_id` from Discord (a snowflake holds its time) and skip the action when it is newer than the cutoff.

### Listeners must survive a reconnect.

(#100)
The config listener died after one DB hiccup, so dashboard changes never applied until a bot restart.
*Avoid:* long-lived listeners restart in a loop and reload their caches after reconnecting.

### State built from gateway events starts empty after a restart.

The logger tells voice joins from moves by the channel it last saw each member in, and that map started empty, so after every restart or new gateway session the first move of each member already in voice was a "join". It was only a wrong log line (marked `shortcut:`) until the voice raid counted joins from it: a restart during a busy event could start a false raid. Root cause: the old value came only from earlier events, which Discord does not replay.
*Avoid:* seed such state from `GuildCreate`, which carries the whole snapshot (`welcome::on_guild_create` seeds `Logger::seed_voice` from `voice_states`, replacing what the guild had), and read the old value under the same lock right before the event overwrites it (`events.rs`). Both must happen before the task's first await: a seed after `app.cfg.await` and a DB write wipes voice updates handled meanwhile, and an old channel read after it lets a member's second update take the lock first so both read the same old channel. `events::run` seeds a `GuildCreate` and records a voice update (`Logger::voice_update`) first, and logs it afterwards with `handle_voice`. `thread_parents` is filled from `ThreadListSync` and thread events, the ticket-category lookup (`parent_of`) only pairs an event with its own audit entry, and Join Raid and heat start empty on purpose (a restart counts from zero, it never counts twice).

### State that lives only in memory or in a step in progress was lost at a restart (2026-12-09, B4, B6, B12, B64).

Panic's executor count was only in memory, so two nukers before a restart and a third after it never started panic. A restart in the middle of a panic start left panic on with no lock and no backup load. An unknown job kind (a rollback to an older image) was deleted. Shutdown posted all held logs before it gave the claimed jobs back, and Docker stops the bot after 10 s. *Avoid:* keep a count that protects against an attacker in a table (`panic_hits`, seeded in `seed_windows`); a multi-step start saves each finished step in its job (`steps`, `done`), and the start queues the rest (`panic_resume`); keep a job of an unknown kind for an hour; at shutdown stop claims and give jobs back first.

### The 2FA lockouts lived in memory.

The 5 wrong codes in 10 minutes, the code replay guard, and the 5 tries in 10 minutes for a rescue claim and for Secure my account were kept in the dashboard process; a restart reset them and a just-used code worked again. *Avoid:* a security counter lives in the database: `dash_fails` (counted by `auth::tries` under an advisory lock, so parallel tries can not pass the limit) and `dash_totp.last_step` (migration 4058). Test: `totp_locks_after_five_misses_and_refuses_replay`.

### The audit catch-up ran two of eight handlers (2026-12-09, B8).

After a restart, missed entries went only through anti-nuke and the AutoMod rule check; the Raider List unban, the verification role check, deleted log messages, deleted webhooks and moderator stats never saw them. The live path also ran those six even for an entry the catch-up had claimed. *Avoid:* one function, `events::on_audit_entry`, runs every handler for both paths, under the entry's claim (`audit_catchup::saw_audit`).
