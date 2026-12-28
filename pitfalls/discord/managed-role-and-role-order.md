# A role change was refused because of a managed role or the order

When: Code gives, takes or ranks roles.
Do: Contain through `antinuke::contain`. A full role list keeps the managed roles. Rank once with `hierarchy::ranked`. A stored role passes `roles::unfit`.
Why: A bot cannot touch managed roles or roles above it, and two roles can share a position.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls, joins and verification.

## Cases

### A bot cannot change its own role, and a role between the bot and quarantine trips a check.

Discord refuses any edit of the bot's highest role ("Missing Permissions", even with Administrator), so hoist and colour cannot go on it. A second role right under the bot would sit between the bot and the quarantine role, and Overview would warn "Quarantine role not right below the bot".
*Avoid:* the bot gets its own display role with no permissions (`sections::show_bot`), placed right under the quarantine role, not under the bot. Auto Setup sets the whole order below the bot in one move (`order_roles`): Quarantine, display role, staff, other roles, Member. A display role a member also holds is never reused (it sits above staff, who then could not moderate that member). Only a role the bot holds, with its name and no permissions, is reused; a made role the bot could not be given is deleted again, so a retry makes no second one. `channel_access` bot roles are managed roles only, so the display role gets no channel access.

### A bot's managed role cannot be removed.

Quarantining a nuking bot failed, because Discord does not let anyone take a bot's own managed role away, and that role kept Administrator. The same hole was in `quarantine_actor` (verification channel delete, command rate limit), the mod `/quarantine` command and the Raider List's Quarantine action, which skipped the shared path.
*Avoid:* every place that contains an actor goes through `antinuke::contain`. It sets the managed role's permissions to 0, then quarantines, and kicks only as a fallback ("Kicked" when the fallback ran). Never write a second quarantine path. Verification's join and time-limit quarantines call `quarantine_as` directly because `verify::on_join` skips bots.

### A filter lived in one caller, not in the shared lookup.

Roles Discord hands out were dropped only in `App::level`, so `permits::resolve` and `top_permit` called directly (enforce permits, Raider List, dehoist, mod commands, voice raid, the dashboard's permit lookup) still gave their permit. *Avoid:* put a rule about which roles count into `permits::top_permit` (here the `unpermittable_roles` table), which every reader goes through.

### A role list without the member's managed roles is refused.

Discord refuses a role list that leaves out a managed role (Server Booster, an integration's role), and refuses to remove one. The quarantine hold set a held member to `[quarantine]` and verification replaced roles with the verification roles, so both failed for a booster; because the hold used `?`, the actor who touched the member was then never quarantined. "Enforce permits" tried to remove a dangerous managed role and stopped at the error, so no log was sent.
*Avoid:* build every full role list with `antinuke::role_list` (the managed roles the member holds now, and no other), and never remove a managed role on purpose: skip `GuildInfo::managed`. Covered: `hold` (now `back_to_quarantine`), `verify::grant`, `enforce_permits`. A saved list is no proof: Unquarantine sent the managed roles as they were saved, so a member whose boost ended or began during the quarantine could not be released (`a_release_sends_the_managed_roles_the_member_holds_now`).

### A saved role id must be one the bot can use.

The quarantine role and main roles took any role id: @everyone, a managed role, one above the bot. Auto Setup then set the "quarantine role" to no permissions, which for @everyone strips every member, and `t!setup` denied it in every channel.
*Avoid:* a role the bot edits or hands out passes `brim_core::roles::unfit` (not @everyone, not managed, below the bot's top role) wherever it is saved: dashboard `put_section` (`check_held_roles`, only ids the save adds), the bot's settings panel for main roles (`GuildInfo::unfit`), Auto Setup and `t!setup` (make a new Quarantine role instead of using an unfit saved one). Not covered: config import and History rollback write the stored JSON as is.

### Role order decides everything.

A live nuke test got 403 because Brim's role was tied with the attacker's. A role between the bot and the quarantine role also breaks quarantine.
*Avoid:* the bot role must sit above every role it acts on, and the quarantine role right below the bot. The security score checks the second one (Move role fix). When a live test gets 403, check the role order first.

### Tied role positions were compared as equal.

On a server whose roles were never reordered, every role sits at position 1. Discord breaks the tie by id, with the older role ranking higher, but Brim compared only the numbers. So `/kick` and `/ban` refused any target with a role, anti-nuke would not strip Admins from a nuker, lockdown and `tshoot lockdown` skipped every role, the security score read them all as level with the bot, and Auto Setup never moved the quarantine role. `security.rs` already ranked ties by id, but other code called it with raw positions.
*Avoid:* rank roles once where they are read from Discord: `hierarchy::ranked` in the bot, `ops::roles_of` in the dashboard and `brim_core::push::live::live_image`, all built on `brim_core::roles::ranks`. Every role list that is compared or written back goes through one of them. Never compare `Role::position` straight from Discord.
