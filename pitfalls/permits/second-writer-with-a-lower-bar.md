# A second way to change something had a lower bar

When: You add or change a way to write a setting, a permit, a message or a lock.
Do: List every way to the same state: page, chat, slash, MCP, import, rollback, bulk. All ask `brim_core::bars` through `access::change_bar` or `config_bar`. Ask for the bar of what is stored and of what is new.
Why: The bar stood in the first way.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, login and MCP, permits.

## Cases

### A bot path had a lower bar than its dashboard twin.

`t!backups load` and `clear` needed only the Custom backups permit while the dashboard asked Admin + 2FA, and `load` ran during a lock (it put back the locked permissions). The dashboard's `backups` section and `lockdown.main_roles` were Editor level although they steer anti-nuke's revert, panic's restore and what the monitors guard. *Avoid:* a change that steers anti-nuke takes anti-nuke's bar (Owner/EO + fresh 2FA) on every path: the bot command (`commands::backup_cmd`), the bot settings panel (`main_roles` while a monitor is on), `put_section`, rollback and import (`api::main_roles_bar`). A restore refuses during a lock or panic in `backup::load`, which the dashboard's job goes through too. Deleting one backup is a clear done in steps (ten deletes empty the store), so `t!backups delete`, `/backups delete` and the dashboard's delete have the same bar, and they and `clear` refuse during a lock or panic (`backup::locked_or_panic`, `recovery::busy`). The Backups settings form is read-only below Owner.

### A message save could drop the actions another person set.

The message route checked the level for pings and webhooks from the request body only. An Editor could save a stored message without its rules, sticky or answer links, and remove what a Trusted Admin set. *Avoid:* `embeds::may_change` reads the stored row once (FOR UPDATE) and asks for the bar of what the row holds, on save, delete, edit sent and delete sent.

### A module switch could stop a part with a higher bar than its own.

Sticky roles moved from Misc (Owner with 2FA) into the Community module, whose switch has the Admin with 2FA bar. An admin could then stop or start sticky roles through the switch. *Avoid:* the bar of a module switch change uses `bars::change_in`, which adds the bar of each part the switch moves (sticky roles while they are on). The section save, the module that a part turns on, `bars::config` (import, rollback, the bot's panel) all use it. A move into a module never lowers a bar.

### A permit limit could be 0 or half set.

The permit save stored any `limits` value. A 0 limit quarantined the member at the first use, and a value with only `per_min` did not parse in the bot (`Limit` needs both). *Avoid:* `permits::clean_limits` checks both numbers in `PERMIT_MINUTE` and `PERMIT_HOUR`, the hour not below the minute; an empty pair is dropped.

### A second way to change something had a weaker check than the main way.

Root cause: a rule was put on the path that was built first, not on the state it protects. Cases: (1) Chat config edits (`t!` settings rows, `t!logging`, `t!pingrole`) took any typed channel or role id, while the dashboard's `check_ids` refuses ids of other servers. (2) The hold whitelist flag `quarantine` on a permit equals the Owner-only quarantine whitelist, but `antinuke_exempt` and the Permits page lock left it out, so a Trusted Admin could grant it. (3) Backup create needed only Editor and the backups permit, worked during a lock or panic, and deleted backups past Max Images, while backup delete needs Owner or Extra Owner, 2FA and no lock or panic: ten creates were a clear. *Avoid:* when you add or review a path that changes some state, list every other path to the same state (dashboard, chat, slash, MCP, jobs) and give it the same check. Fixes: chat `resolve`, the two ticket commands and `t!whitelist` check ids against this server (removing takes an id as given); `quarantine` is in `antinuke_exempt` and the UI `owner_only`; backup create is Owner or Extra Owner (no 2FA) on the dashboard and in chat; `backup::save` refuses every backup during a lock, panic or nuke (also when the queued job runs, and checked after its snapshot, since panic can start during the reads); only automatic backups delete the oldest, and they skip a lock (its overwrites would become the restore source); a rollback runs `check_ids` and `check_held_roles` on every section it changes. MCP writes and Auto Setup need no change.

### A section never saved is null, not empty (bars)

`bars::only_keys_changed` compared a null `before` section with an `after` that had only the changed key, so a Trusted Admin's first quarantine role (a Fix on a server with no saved anti-nuke section) was asked for owner level and Fix all was refused. Null now counts as an empty section. Found by the e2e step "Fix all" in `tests/e2e/deep.js`, which presses Fix all as a Trusted Admin and as an owner.

### A Trusted Admin could give the quarantine role itself dangerous permissions or a channel override.

This reached every quarantined member, staff too, around the staff release rule. *Avoid:* `guard_perms` asks for Owner or Extra Owner when the role (or role override) is the quarantine role. A Trusted Admin's change is undone and logged, never punished.

### A Trusted Admin could hand a permit role with the anti-nuke or quarantine whitelist (or View Staff Activity) to an alt in Discord.

In a server whose permits are not listed by member, `guard_permit_roles` let every immune actor through, while the dashboard's `keep_exemptions` kept those permits Owner/EO only. *Avoid:* the bot twin asks the actor's level. Owner and Extra Owner pass. A Trusted Admin's grant of such a role (`owner_only_roles`) is taken back and logged, nobody punished. This includes roles with dangerous permissions, which `guard_perms` spares for a Trusted Admin. A bot path is never weaker than its dashboard twin.

### A Trusted Admin turned on a module that only the owner may

Setup turned the modules it needs on by itself, after the picked settings had their checks. So a switch that was refused a moment before went on all the same.

*Avoid:* every change of a section in a setup goes through `Design::section`, the module switches too (`Design::turn_on`). Each switch is a change of its own, so one refusal stops no other, and the result says who can.

*Check:* the test `a_module_switch_of_the_owner_stays_as_it_is` (crates/dashboard/src/auto_setup/runs.rs).

### A turn-on from a settings page could still be refused.

A settings page fills every empty value with its default and saves the whole section. A stored section that lacks a key with a default then differs from the saved one in that key, and `bars::only_turns_on` counts a value that goes from null to its default as a change. So an Editor who only turns a protection on from its page can be asked for Trusted Admin with 2FA. The Overview switch sends only the stored values and `enabled`, so it works. *Avoid:* every dashboard writer asks the bar through `access::change_bar` (one section) or `access::config_bar` (a whole config: Overview Fix, rollback, import), and both compare against the stored values with their schema defaults filled in (`schema::defaults_kept`), so null to default is no change and every other change keeps its bar. The UI does the same: a field reads an empty saved value as its default before it decides if a switch is on. The check: `schema::tests::a_turn_on_from_the_page_keeps_the_editor_bar` and `access::tests::a_whole_config_write_keeps_the_editor_bar_for_defaults` (a real off to on passes, null to default is no change, every other change is still refused).

### An Editor could turn a protection off, and each writer had its own bar.

The bar of a settings save came from the section name only, so an Editor could switch off or weaken Auto Mod, Join Gate, Join Raid, Verification, Lockdown and Logging, and delete every Discord AutoMod rule. Import, rollback, the bot's settings panel and the Overview Fix each had their own copy of the rule, and the copies did not agree (main roles were Owner on one path and Trusted Admin on another). *Avoid:* every writer asks `brim_core::bars` (`change`, `config`), the one table. A protection change that is not only a switch going on needs Trusted Admin with 2FA. A new writer of config calls `bars::config` with the before and after values; it never keeps a list of its own.

### Dashboard lock buttons skipped the lock permits.

Lock, unlock and lock update on the dashboard needed only Editor, so a member could lock a server type or lift a lock that chat would refuse them, also during panic mode's mod command lock. *Avoid:* below Trusted Admin, `may_lock` asks the same permits as chat (`lockdown` or `lock_updates`, plus `missing` for each kind, shared in `automod::lockdown`) and refuses while `mod_lock` is on. The per-permit command rate limit of `gated` is not mirrored (no dashboard rate limits yet).

### Some switches weaken a protection when they go on.

The first "only turns on" rule let any switch go from off to on at Editor level. But `joinraid.suspicious_only`, `joingate.require_all`, `joingate.exclude_trusted_bots` and `logging.ignore_embeds` make a protection weaker when on. *Avoid:* only an `enabled` switch going on counts as turning a protection on (`bars::only_turns_on`). Every other change of a protection has the Trusted Admin with 2FA bar. A route that writes a protection outside the section save (for example a new Discord AutoMod rule with a punishment) asks the same bar.
### The golden channel setup turned Protection on without its bar

The setup makes the channel and turns the Protection module on with it, and asked only Trusted Admin with 2FA. With Panic Mode set up, the Modules page lets only the owner or an Extra Owner move that switch. *Avoid:* a setup that turns a module on asks `access::config_bar` for that switch before it makes anything in Discord. Test: `the_golden_channel_setup_asks_the_module_bar`.
