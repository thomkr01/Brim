# The Member role of setup had every permission of @everyone

Setup made the Member role with no `permissions` in the body. Discord then copies those of @everyone, and on a new server that has Mention @everyone. Brim calls such a role dangerous, so it did not give it, and nobody passed verification.

*Avoid:* a role body comes from `brim_core::make::role`, which always names the permissions. A Member role from an older run is repaired only when its id is in `auto_setup_runs.made`. A role the owner made or picked is never changed (only a Mention @everyone that it copied goes, see setup-lock-stopped-nobody.md): when Brim may not give it, setup says so before it starts.

*Check:* the test `only_brims_own_member_role_is_repaired` (crates/dashboard/src/auto_setup/runs.rs).
