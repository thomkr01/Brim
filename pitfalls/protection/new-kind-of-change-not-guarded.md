# A new or rare kind of change was not guarded or counted

When: Discord has another event, overwrite or audit type that gives power or deletes something.
Do: List every way to get the same effect and send each through the one guard. A new action needs its entry in the action list, its card and its undo. Leave normal staff work out on purpose, and say so.
Why: The guard named the common way only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### A channel made in a staff category counted as a dangerous grant.

Discord copies the category's overwrites into a new channel, so the create entry carried allows the category already gave. *Avoid:* only the dangerous allow bits beyond the parent category's overwrite for the same role or member count.

### A channel overwrite gave dangerous permissions past the grant guard.

After role grants were guarded for everyone, a non-immune member (or a bot with the `antinuke` whitelist flag) could still give a staff role or a single member Manage Messages, Manage Channels or Administrator-like rights in a channel: the overwrite guard watched only @everyone and the main roles, only with `monitor_channel_perms` on, and exempted the whitelist flag. Root cause: the same rule was built once per Discord object (role, member, overwrite) and only the role half was moved to `is_immune`. *Avoid:* `ChannelOverwriteCreate`/`Update` are grants in `guard_perms`: any role or member overwrite (`options.type` "0"/"1", member ones undone with `PermissionOverwriteType::Member`) that gains a `DANGEROUS_PERMS` allow bit is undone unless `is_immune`, always on, with the live re-read and the current denies kept. `strict_mode`, `strict_member_roles` and `monitor_channel_perms` were removed (serde ignores the keys in old configs and exports; `AntinukeCfg` has no `deny_unknown_fields`). Brim's own entries (Channel Setup, lockdown, panic, backup restore and the dashboard, same bot token) are skipped by `actor == app.me` in `on_audit_as`. Also: a failed undo is logged as failed, not as undone; a looping MemberRoleUpdate take-back (a reaction-role bot) is logged through `take_back_log_due`; a dangerous role that also carries a permit is handled only by `guard_perms`; an unreadable lock state falls back to the live roles and then takes the roles back unpunished; a replayed RoleCreate removes only the dangerous bits the role still holds; BotAdd reads the bot's role a second time before it gives up. Other overwrite paths already covered: `hold_overwrite` (quarantined members, quarantine whitelist, may act on the same entry), `guard_lock` (lock snapshots), `verify::given` (verified channel access).

### A new channel with a dangerous allow was not a grant.

The grant guard read role creates and bot adds only, so a nuker could make a channel whose overwrite gives a role Manage Channels or Manage Messages. *Avoid:* `ChannelCreate` goes through `guard_perms`; the dangerous allows are taken off the live overwrite and the maker counts as a grant.

### A new delete type was not watched.

Deleting threads and forum posts (audit type 112) was not an anti-nuke action. *Avoid:* the "Thread & forum post deletions" card (`Action::ThreadDelete`, opt-in, nothing to restore). A new action needs the enum, `ALL`, `watched`, the dashboard's `NUKE_CARDS` and the UI's `NUKE_WORDS`.

### A role that Brim made again kept dangerous permissions.

`track_created` saved the role as the nuker made it. *Avoid:* when the creator is not immune, `track_created` takes `DANGEROUS_PERMS` off first.

### Another bot's role skipped verification.

An autorole or reaction-role bot handing out the verification role verified members without Brim. The quarantine hold took such a role back only for a join quarantine and only with anti-nuke on (#170), so verification without "quarantine on join" had no check. The rule lived in the anti-nuke hold, not in verification.
*Avoid:* a rule about who may hand out a role sits with the feature that owns the role. `verify::given` takes back a verification role a bot (not Brim) gives a member who held none, logs it in the verification log, punishes nobody. Staff giving it by hand is fine; turning verification off lets another bot verify. A held member is left to the hold.

### Containment kept the nuker's older webhooks.

Only webhooks made during the nuke were deleted, so a webhook made the day before still posted spam. *Avoid:* `drop_webhooks_of` deletes every webhook of the nuker, of any age, when backups may delete webhooks.

### Dangerous grants were guarded only behind strict mode and the whitelist flag.

`guard_perms` undid a role created with Administrator (or another `DANGEROUS_PERMS` bit), a role given one, or a member given such a role only with `strict_mode` or `strict_member_roles` on (both off by default), and a permit with the `antinuke` whitelist flag (a bot's too) exempted the actor. A bot added with Administrator on its own role was not checked at all. Root cause: a rule from "trust comes from Brim, never from Discord rights" was built as an opt-in toggle with the module's general whitelist. *Avoid:* RoleCreate, RoleUpdate, MemberRoleUpdate and BotAdd grants are always guarded and exempt only `is_immune` (Owner, Extra Owner, Trusted Admin); a failed lookup undoes without punishment. A bot's own role is judged once, on the BotAdd entry with the adder as actor: the RoleCreate of a role with `tags.bot_id` is skipped (Discord's docs do not say whom that entry names), and a MemberRoleUpdate never judges a managed role. The toggles were removed later. `guard_permit_roles`, the join gate bot filter and the hold already ask `is_immune`/the quarantine whitelist; the vanity guard keeps its toggle and whitelist on purpose.

### Manage Roles handed out a whitelist.

Anyone with Manage Roles could give themselves a role that carries a permit (and its anti-nuke whitelist), then nuke uncounted. Root cause: who may hand out a permit's role was left to Discord's hierarchy.
*Avoid:* giving a member a permit role is a guarded action (`antinuke::guard_permit_roles`): the role is taken back and the actor quarantined unless Owner, Extra Owner or Trusted Admin. Runs with anti-nuke on, after `guard_perms`, also for a self-grant. Only a guarded permit counts (owner decision): every permit except the weak ones in `permits::WEAK_PERMS` and `WEAK_WHITELIST` (cases, notes, mod stats, reports, tickets; word, link and report immunity; automod immunity is guarded). Reaction-role, level and autorole bots hand the weak ones out, so they are only logged. List the weak ones, never the strong ones: listing the strong ones missed the per-action `wl_*` flags (the original D16 attack), revert, backups, appeals and `lock_*`. A new permit is then guarded by default.

### Mass role removal from members was not counted by anti-nuke.

`watched` had no action for a `MemberRoleUpdate` that takes roles. *Avoid:* `Action::RoleRemove` (opt-in card, heat 15 as a timeout) counts by heat only (`heat_only`: left out of `watched`, so it never trips a minute or hour cap) and is undone by `Inverse::AddRoles`, which adds each role back one by one (`RestoreRoles` replaces the whole list and would drop roles given since). A new action needs `watched`, `inverse`, `undo`, `undo_text`, `run_inverse`, the dashboard's `run_inverse`, `NUKE_CARDS` and the coverage note.

### Nobody learned that Brim's role was moved down.

A role ranked above Brim cannot be protected, taken or given, and nothing told staff. *Avoid:* `antinuke::role_moved` compares the roles above Brim before and 5 seconds after a role move, and logs and DMs the owner about each new one.
