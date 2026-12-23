# One text for two causes of a refused role order

Discord answers "missing permissions" (403, 50013) to a role order when a role stands too high, and also when Brim has no Manage Roles. Setup, a Channel Setup push, a backup load and "Move role" always said to drag Brim's role to the top, which does not help in the second case.

*Avoid:* the text for a refused role order comes only from `brim_core::roles::refused`, which gets what Brim's roles and @everyone let it do (`crate::make::places` in the bot, `reach::bot_base` in the dashboard). When one answer from Discord has more than one cause, look at what Brim knows before the text names one.

*Check:* the tests `a_refused_order_names_what_is_missing`, `an_order_refused_without_manage_roles_names_it`, `a_role_order_gives_each_role_its_own_place`, `a_restore_sorts_a_server_nobody_sorted`.
