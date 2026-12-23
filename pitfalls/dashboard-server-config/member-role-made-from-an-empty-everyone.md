# A new Member role could do nothing

The Member role gets what @everyone may do. After a setup @everyone has nothing, so the role that the Fix made then had nothing either: members could not write or talk, no row said it, and a setup did not repair it.

*Avoid:* one rule for the role in a setup and a Fix, `security::member_role_perms`: the safe part of @everyone, or `MEMBER_SET` when Brim emptied @everyone (`way_in::emptied`). A role that a Fix makes is noted in `auto_setup_runs.made`, so it is repaired later. Where the server itself closed @everyone, no role is made and the person is asked for theirs.

*Check:* the tests `a_new_member_role_lets_members_talk` (crates/dashboard/src/auto_setup/runs.rs) and `the_members_role_never_gets_a_dangerous_permission` (crates/antinuke/src/security.rs).
