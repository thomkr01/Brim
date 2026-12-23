# The list of members who lose a role named people with a colour role

The list before "Remove dangerous roles" is turned on used a stricter rule than the bot. A colour role that copied Mention @everyone from @everyone was on it, though it gives nobody anything.

*Avoid:* the bot and the list ask one function, `brim_antinuke::dangerous_beyond_everyone`.

*Check:* the test `a_colour_role_is_not_on_the_list_of_dangerous_roles` (crates/dashboard/src/auto_setup/runs.rs).
