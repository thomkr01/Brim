# A role that adds nothing counted as dangerous

When: Code lists or strips dangerous roles.
Do: Ask `brim_antinuke::dangerous_beyond_everyone`. What @everyone has itself makes no role dangerous.
Why: The role was looked at without @everyone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, dashboard server.

## Cases

### A colour role counted as dangerous

A role made in Discord without named permissions copies those of @everyone, and on a new server @everyone holds Mention @everyone. "Remove dangerous roles" counted such a role as dangerous and took colour, game and age roles from every member without a permit, though they gave nothing a member did not have.
*Avoid:* what @everyone holds itself makes no role dangerous. The bot and the dashboard's list of who loses roles ask one function, `brim_antinuke::dangerous_beyond_everyone`, with the permissions from before a role lock. A step that takes Mention @everyone from @everyone takes it off the roles that only copied it first, or they become dangerous at that moment (`auto_setup.rs::lock_holds`).
*Check:* `enforce_permits_skips_managed_roles` and `only_dangerous_roles_below_the_bot_are_taken`.

### The list of members who lose a role named people with a colour role

The list before "Remove dangerous roles" is turned on used a stricter rule than the bot. A colour role that copied Mention @everyone from @everyone was on it, though it gives nobody anything.

*Avoid:* the bot and the list ask one function, `brim_antinuke::dangerous_beyond_everyone`.

*Check:* the test `a_colour_role_is_not_on_the_list_of_dangerous_roles` (crates/dashboard/src/auto_setup/runs.rs).
