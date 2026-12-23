# A page saved a verification role that Brim may not give

A main or verification role with a dangerous permission, or above Brim's role, was saved without a word. Brim then gave it to nobody, and hiding the channels shut every new member out.

*Avoid:* a save that adds such a role is refused with the one thing to do (`give_role::unfit`, the bot's own rule). A role that is saved already does not stop another change of the section. The setup says it before its first change (`blocks`, kind `role`), and the standard set does not hide channels while no role can be given (`channel_access::blocked`).

*Check:* the test `a_role_brim_may_not_give_is_refused_before_it_shuts_anyone_out` (crates/dashboard/src/auto_setup/runs.rs).
