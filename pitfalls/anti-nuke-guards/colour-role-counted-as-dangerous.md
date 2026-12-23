# A colour role counted as dangerous

A role made in Discord without named permissions copies those of @everyone, and on a new server @everyone holds Mention @everyone. "Remove dangerous roles" counted such a role as dangerous and took colour, game and age roles from every member without a permit, though they gave nothing a member did not have.
*Avoid:* what @everyone holds itself makes no role dangerous. The bot and the dashboard's list of who loses roles ask one function, `brim_antinuke::dangerous_beyond_everyone`, with the permissions from before a role lock. A step that takes Mention @everyone from @everyone takes it off the roles that only copied it first, or they become dangerous at that moment (`auto_setup.rs::lock_holds`).
*Check:* `enforce_permits_skips_managed_roles` and `only_dangerous_roles_below_the_bot_are_taken`.
