# Lists of dangerous permissions disagreed

When: Code decides if a Discord permission is dangerous, or you upgrade twilight.
Do: Use `brim_antinuke::DANGEROUS_PERMS`, and for staff permit roles `STAFF_DANGEROUS`. After a twilight upgrade, the patch for unknown permission bits must still be there.
Why: Each part had its own list.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, Discord calls.

## Cases

### The security score missed a main role with Mention @everyone.

The role loop and `stripped` used `DANGEROUS` for every role but @everyone, while the overwrite check used `EVERYONE_DANGEROUS` for main roles too. *Avoid:* `role_mask` gives @everyone and the main roles `EVERYONE_DANGEROUS` in the role row, `strip_targets` and `stripped`. Staff roles stay out (`staff_mention_note`).

### Three lists said which Discord permissions are dangerous, and they disagreed.

Anti-nuke, verification, quarantine, backup restore and the security score read `DANGEROUS_PERMS` (9 permissions); the role lock had its own list of 15; `info` had its own names. A role with View Audit Log, Manage Nicknames, Manage Expressions, Manage Events, Manage Threads and Posts or Mention @everyone was taken by a lock but not guarded by anti-nuke. *Avoid:* `brim_antinuke::DANGEROUS_PERMS` is the one list and `PERM_NAMES` its names; the role lock's `DANGEROUS` is that constant; `/tag dangerous-permissions` lists it. A new feature that judges a permission dangerous reads it, never its own list. One exception: Mention @everyone on a staff permit role (Auto Setup gives it); use `STAFF_DANGEROUS` for those roles (security score, giving a role).

### Twilight drops permission and user flag bits it does not know.

Twilight 0.18 deserialized `Permissions` with `from_bits_truncate`, so every role and overwrite the bot read lost unknown bits and every read-modify-write sent them back without them. Live, one role lock and unlock took 1<<47 and 1<<48 (Set Voice Channel Status) off @everyone, Member, Admins and Moderators, with nothing logged. The snapshot was truncated at the read, so `from_bits_retain` at the write alone would not help. Hit: panic's lock, channel locks, backups restore, anti-nuke `Inverse::RolePerms` and bot-role record, permission undo, `general` role tweaks, panic's category exempt.
*Avoid:* the workspace patches twilight-model (`vendor/twilight-model`, `[patch.crates-io]` in `Cargo.toml`) so `Permissions` deserializes with `from_bits_retain`; re-apply that one line on every twilight upgrade. `exclude = ["vendor"]` keeps the vendored tests out of the workspace run. A `[patch]` left at an old version is ignored with only a warning, so the guard is `lockdown::tests::twilight_keeps_unknown_permission_bits` (no DB). Turn a stored u64 back into `Permissions` with `from_bits_retain` before writing it to Discord; `from_bits_truncate` only for reading names (`render::perm_names`), checking known bits (`setup`, `events::public`) and constants. Exact u64 shape checks (`verification_shape`) now see unknown bits too, which is right. The dashboard uses raw strings, not affected. Test: `a_lock_and_unlock_keep_unknown_permission_bits`.
User flags too: `UserFlags` is read with `from_bits_truncate`, so `public_flags` never holds Discord's undocumented spammer bit (`1 << 20`).
*Avoid:* read such a bit from the raw gateway JSON before twilight parses it, like `spam_flag` in `crates/bot/src/main.rs` (the loop reads raw messages instead of `next_event`).
