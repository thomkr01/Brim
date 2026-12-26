# A switch or limit was checked in one place only, or two switches together did nothing

When: A feature has a switch, weight or limit, and more than one place can start it.
Do: Check the switch once inside the shared entry point. Then try every mix: this one off, the system it defers to off, weight 0.
Why: Each caller had its own idea of "on".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, Auto Mod links, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### "Load the latest backup when Panic mode starts" had no switch of its own.

Panic mode loaded a backup whenever backups and their restore were on, and the restore switch also steers Anti Nuke's own put-back of a nuker's deletes, so an owner could not keep one and turn off the other. *Avoid:* `panic.load_backup` (default on, the old behaviour) gates only the panic step (`panic.rs`, `PanicStep::LoadLatestBackup`); `revert_actor` keeps reading `backups.restore`. The panic report shows the same "Backup System is disabled" text for both.

### A join-quarantine undo was silent with anti-nuke off.

Roles given to an unverified (join-quarantined) member were taken back with no log, so staff never learned who gave them. *Avoid:* the `on_join` branch of `hold` logs who gave which roles and that nobody was punished when `punish` is false. Who is exempt did not change (a verify permit exemption is asked separately).

### A nuker under every limit, or with quarantine off, never reached panic.

Anti-nuke heat at 100 % only counted towards panic, which needs 3 distinct accounts, so one nuker spreading actions over several cards below each limit was never stopped; and Quarantine On Limit off dropped the Panic step with the quarantine. Root cause: one switch or signal fed only the step next to it.
*Avoid:* 100 % anti-nuke heat contains and reverts like a limit (`antinuke::breach`), and `nuke_plan(false)` still ends with Panic. When a switch turns one step off, check the steps after it still run.

### A permit without its own limit had none.

Auto Setup gives Admins and Moderators ban and kick without limits, and anti-nuke skips the bot's own audit entries, so a hacked mod could mass-ban with `t!ban id1 id2 …` where the same account in Discord's UI would be quarantined at the anti-nuke limit. A breach of a permit limit quarantined them but left the bans already made.
*Avoid:* `permits::command_limit` falls back to anti-nuke's limit for the same action (`commands::nuke_fallback`: ban, kick and timeout, one less, as a permit limit trips past its value and anti-nuke at it; only with anti-nuke on). Under that fallback bans and kicks share one rate limit key (`commands::limit_key`), as they share anti-nuke's card (per-action keys let a mod do the limit in bans and again in kicks). On a breach `gated` quarantines and runs `antinuke::revert_breach` (the actor's last hour, case bans included). Every staff command goes through `gated`; the dashboard's own rate limit is D24.

### A switch checked in only one of two call sites.

`on_audit` calls the quarantine hold from two places. Kicks, bans and timeouts checked `quarantine_hold`, role changes did not, so staff were quarantined with the switch off.
*Avoid:* when a feature has a switch, grep every caller of its entry point and check the switch in each, or check it once inside the function. `hold` checks it inside, after the join-quarantine branch: an unverified joiner's role change is always undone (that punishes nobody); only the punishment follows the switch.

### An instant filter did nothing at weight 0.

Invites, scam links, bad sites, NSFW and blacklist hits only acted when their heat weight was above 0, and only when the member's heat passed the max. *Avoid:* `Breakdown::instant` records an instant part whatever its weight. The weight only adds heat toward the Auto Timeouts.

### The adder of an unauthorized bot got the harshest action of all the bot's filters.

`adder_action` was the harshest action over every filter the bot matched, so a No Avatar ban banned the member who added it. *Avoid:* the adder gets the Unauthorized Bot filter's own action.

### The in-Discord settings panel (`joingate 1a ?on`) saved the part on but left Server Joins off.

*Avoid:* both writers use `module_to_turn_on`; the panel asks for the same bar (Owner, Extra Owner or Trusted Admin with a fresh 2FA).

### The instant filter cards said the action waits for heat.

The help text was written when every filter waited for the heat max. *Avoid:* the schema marks instant filters (`INSTANT_FILTERS`, `instant`), and the form text follows it.

### The Join Gate spammer card took the Rename action.

`spammer` had no `no_rename`, and the test loop listed six filters, not seven. *Avoid:* every account filter except the username filter has `#[serde(deserialize_with = "no_rename")]`, and the test lists every filter.

### Two settings that together meant "do less".

A filter action Timeout without its own duration hands the length to the strikes; with the strikes' auto timeouts off that became a delete only. *Avoid:* when a setting defers to another system, check what happens when that system is off. `automod::own_action` uses the strike timeout length then.

### Undo guards ran only with anti-nuke on.

`on_audit_as` returned early when anti-nuke was off, before `guard_permit_roles`, `hold`, `hold_overwrite`, `guard_lock` and `guard_perms`. So a Discord Manage Roles holder could hand out a permit, a quarantined member could be given roles back, a lock or strict mode was not enforced, and a weak permit role was only logged. *Avoid:* `on_audit_as` runs every guard with `punish = cfg.antinuke.enabled`; with `punish` false a guard undoes and logs "Anti-nuke is off, so nobody was punished" instead of `quarantine_and_revert`, and only the counting stops. Rules that come from "only permits act" must not hang on a module switch. `handled_audit` records entries with anti-nuke off too, so a catch-up does not undo an entry twice. `verify::given::hold_takes_it` dropped its anti-nuke check with it, or verification and the hold would both act on one grant. Still gated on anti-nuke, correctly: `voice_nuke::fetch` (counting only).

### With anti-nuke off, the hold logged an undo that never happened.

A kick, ban or member edit of a quarantined member cannot be undone, but with `punish` false `hold` sent "undone where it can be" for them. *Avoid:* with anti-nuke off, `hold` returns without a log for `MemberUpdate`, `MemberKick` and `MemberBanAdd`. A log line must say only what the code did.
