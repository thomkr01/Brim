# Old roles were removed before all members had the new ones

When: You replace a role of members, or strip roles as part of a join or verification step.
Do: Remove the old role only after each add went through. An empty target list means refuse and log, never "strip all". Only a real join quarantine replaces roles.
Why: The removal did not depend on the result of the add.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod links, joins and verification.

## Cases

### "Quarantine on join" replaced the roles of members who were not held.

`grant` replaced the role list when `quarantine_on_join` was on, so a never-quarantined joiner, an old member, or one just released by `t!verify` lost every role. *Avoid:* only `replace_roles` or a real join quarantine (`quarantine_kind == Some(true)`) replaces roles; otherwise roles are added.

### A deleted main role made "Move to main roles" a dead end.

The Security score fix refused to run with "a main role no longer exists" when one saved main role was deleted in Discord, without naming the role or a way forward. Saved role lists keep ids of deleted roles (nothing cleans them), and the fix required every id to exist. *Avoid:* skip saved roles that no longer exist and act on the rest. When none is left, say where to pick them again (Lockdown > Main roles). Other dashboard fixes and the lockdown plan already work from the live role list.

### An empty safe role list stripped every role at verification.

`grant` replaced the member's roles with the safe verification roles. With no safe role (all above Brim, or deleted), the list was empty and the member lost every role. *Avoid:* `grant` refuses when no safe role is left, and logs why.

### Exempt roles were cleared after a failed move.

*Avoid:* the old roles are cleared only when every member was moved.
