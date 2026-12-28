# A permit outlived a quarantine, a leave or a new owner

When: You change when a permit counts, or give a permit role to a member.
Do: A person in quarantine has no permit level. Check the quarantine before and after each give. Keep a leaver's level for 10 minutes only. A new server owner starts with no old trust.
Why: The permit row stays while the person's state changes.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification, login and MCP, permits, restore and undo.

## Cases

### A leave and a later ban were read as one event.

`left_level` kept a leaver's level for 10 minutes, so a member who left by themselves and was banned by id later looked like a kicked or banned permit holder, and the actor was punished. *Avoid:* keep the leave time (wall clock) with the level; a kick or ban entry uses it only when the entry's snowflake time is not more than 5 seconds after the leave.

### A leaver's level was gone before the audit entry asked for it.

A kick or ban outside Brim is judged by the victim's level, but MemberRemove can run `permits::forget_member` before the MemberKick or MemberBanAdd audit entry comes in, and `App::level` gives a non-member nothing, so every kicked permit holder read as "no permit". *Avoid:* `permit_sync::on_leave` keeps the level a listed leaver held for 10 minutes (`permit_sync::left_level`, in memory) before it forgets them; `antinuke::guard_rank` reads that, else `permits::resolve` by id, and the live level only for a timeout. When code deletes trust on an event, check every later reader that judges the same event.

### A permit by id outlived the quarantine and the leave.

When roles carried permits, a quarantine (strips roles) and a leave took the permit with them. By user id, a quarantined holder and a user no longer in the server still resolved to their permit in `top_permit`, `App::level` and the dashboard's `permit_perms`. *Avoid:* `permits::top_permit` gives no permit to a user with a `quarantines` row (both paths); `App::level` and `permit_perms` give nothing to a non-member (a fetch error stays an error, see "guild_member errors"), as `level_of` does for EO/TA; a dashboard save refuses a new permit member who is not in the server. When trust moves from a role to an id, list every way losing the role used to remove the trust and keep each one.

### A permit gave a role back while a quarantine started.

`guard_permit_removal` checked the quarantine once, before the give. A quarantine that started during the Discord call got the role back. *Avoid:* check the quarantine again after each give and take the role back when one started.

### A permit sync gave a role to a member quarantined during the run.

`permit_sync::roles` read the quarantine list once, then made one REST call per change for minutes. *Avoid:* right before each give, check the quarantine again and skip the member as held; after a give, check again and take the role back if a quarantine began during the call (its saved roles miss it). A long loop of REST calls re-reads any state a guard depends on.

### A quarantine that began during a give left the role on

The passes that give a role read the quarantine list once, or just before the give. A quarantine writes its row first and then sets the member's roles, so one that began while the give was on its way took away the roles from before, and the new role came after it: a quarantined member who saw the server.
*Avoid:* ask the database right before each give and once after it, and take the role back (`permit_sync::undo_if_held`). It costs no Discord call unless it happened.
*Check:* `a_quarantine_during_a_give_takes_the_role_back`.

### A release from quarantine lost the roles that it gave back

A release gives the roles back first and deletes the `quarantines` row after Discord answers. The member update of that same call came in between: the row still said "quarantine", so the member had no level, and "Remove dangerous roles" took a Trusted Admin's roles again. *Avoid:* a check that reacts to Brim's own change asks if the change is done (`antinuke::Releasing`), and the sweep looks again. Test: `a_release_keeps_a_trusted_admins_roles_with_remove_dangerous_roles_on`.

### A rollback's save kept a permission stamp it did not earn.

`saved_level` said a Trusted Admin saved the message, but the previous image's save changes the text without touching that column, so an Editor's text could ping after the roll forward. *Avoid:* a stamp that grants something is valid only together with a marker the older image cannot keep in step (`saved_at = updated_at`); any write by older code then voids it.

### A transferred server kept its old owner's trust.

Ban Sync groups servers by Discord owner, so a server transferred to you joined your group with sharing on and could ban people in all your servers; the DM said it had left its group. Its Extra Owners and Trusted Admins (set by the old owner) kept full control. An owner change only moved the server between groups; it never asked whether the new owner wants what came with it.
*Avoid:*
- On an owner change (`bansync::on_owner`, GuildCreate and GuildUpdate) switch `ban_sync.enabled` off and remove EO/TA in one transaction with the `guild_owners` update and a config version, store what was removed (`owner_handovers`, migration 3920), and let only the new Discord owner keep it (Overview row "Ownership changed", `ops::keep_staff`). Keeping never turns Ban Sync on; the new owner does that with 2FA, and it then groups with their own servers.
- The dashboard memoizes the Discord owner for 30 s, so the old owner could still switch Ban Sync on or add himself as Extra Owner: `api::is_discord_owner` (used by every owner-only write and `level_of`) also refuses when `guild_owners` names someone else or the user is `owner_handovers.old_owner`.
- EO/TA were not all: permits the old owner set stayed on (his alt with an owner, full-immunity or dashboard-edit permit kept power); the card gave back all staff with one click and showed only counts; a rollback to a version from before the change wrote old EO/TA, permit roles and `ban_sync.enabled = true` back; `keep_staff` took row locks before the config lock (reverse of `on_owner`: deadlock); `on_removed` deleted the `guild_owners` row, so an owner change while the bot was out looked like a first sight. Fix: `on_owner` also deletes the roles of permits with `owner`/`dashboard_edit` or the `all` whitelist and stores them (`owner_handovers.paused_roles`, migration 3921), names the weaker permits that stayed on (`other_permits`, listed by the card and the Ban Sync page: `ops::weaker_permits`), and records a handover row on every owner change. Overview shows one row per paused person or role (name, id, previous owner marked), each with its own Keep, plus Dismiss. `api::rollback` keeps EO, TA, the roles of strong permits and Ban Sync off for a version older than `owner_handovers.at` and says so (`held`). Every dashboard writer of the permit tables takes the config lock first (`store::write_permits`, `keep_staff`, `claim_key`). `guild_owners` rows stay when the bot leaves; groups skip servers in `guild_left`; the next GuildCreate compares with the kept owner.
- The pause list named only `owner`, `dashboard_edit` and `all`, so permits with `antinuke`, `quarantine` or a `wl_*` flag, and the `antinuke.quarantine_whitelist` user ids, kept their exemptions; the rollback hold-back looked at the old version alone, so a permit made weak before the change got its guarded perms back. Fix: one rule in core, `permits::guarded`: every permit is guarded except perms outside `GUARDED_PERMS` with only `WEAK_FLAGS` (filter and report flags), so a new flag is guarded by default; `on_owner` and the dashboard's rollback both use it. `on_owner` clears the quarantine whitelist into `owner_handovers.quarantine_whitelist` (migration 3923), kept per person on Overview. A rollback never makes a role guarded again: a permit guarded in the old version keeps its current roles when guarded now, keeps its current perms when weak now, and comes back without roles when gone.
- The Ban Sync copy cancel ran after the commit, so a failure left the old group's copies pending and the retry found the owner recorded and did nothing: the cancel is in the transaction; after the commit only cache drops and best-effort DMs run.
- A failed `on_owner` was not retried, so the new owner had no Owner level until the next guild event: events call `bansync::owner_seen`, which queues `owner_check` on failure (reads the owner from Discord, retries on the job lease). The dashboard checks the memoized owner against a Discord answer at most 2 s old (`Discord::guild_owner_fresh`; a lookup error counts as not the owner): when Discord confirms the user but `guild_owners` still names the previous owner, the user keeps Owner level and a retry is queued, but owner-only writes (Ban Sync, Extra Owners, Keep, purge) wait until the bot has paused the previous owner's staff.
- A retry dropped after repeated failures was queued again on every dashboard request and filled the log: `owner_state` queues at most one `owner_check` per server and hour (per dashboard process). While that reset waited, the real owner could not remove the previous owner's Extra Owners: `put_permits` allows an Extra Owners change that only removes people when Discord confirms the user (`owner_state == Some(false)`), never one that adds.

### A Trusted Admin in quarantine kept the Trusted Admin level.

`level_of` and `permits::resolve` read the TA table and nothing else. *Avoid:* a TA with an open quarantine row has no TA level, on the dashboard and in the bot. EO and the server owner are not changed by this.

### The rescue key outlived an ownership change for good.

`claim_key` never looked at `owner_handovers`, so a previous owner could claim their key and become Extra Owner in the new owner's server at any time. A fix keyed on the one `owner_handovers` row per guild was wrong: its `at` moves on every change, so a second change brought an expired key back or gave an old key 7 more days. *Avoid:* a key made before the last handover (`owner_handovers.at > rescue_key.created_at`) works for `RESCUE_GRACE_DAYS` (7) and is then refused (`permits::rescue_expired_sql`, built from the constant; one SQL for the claim, the prompt and the bot's job). `on_owner` deletes, in its transaction, a key made before the previous handover, so only the handing-over owner's key gets the 7 days, once, and sets `at = clock_timestamp` after the config lock. `rescue_regenerate` checks the owner and the 7 days and inserts under the same lock, and refuses inside the 7 days with the date. Then the physical owner gets a full-page prompt (`page_access` `rescue_prompt`, `RescuePrompt`; a new key refetches the access) and a DM from the `rescue_expired` job that `on_owner` queues. Test claim, prompt and regenerate inside and after the 7 days, a key made after the handover, and a second handover (bot `a_second_owner_change_...`). No migration.
