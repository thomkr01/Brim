# The saved layout took in role moves that Brim did not make

Layout Guard takes what a setup wrote into the saved layout. A role order call names many roles, and each took its new number, while the others kept the old one. So a new role could look higher than a role above Brim, and a role that somebody had moved above Brim's counted as moved by the setup.

*Avoid:* a role order call moves only roles below Brim's own. The numbers of two different days are never mixed: `layout::place_roles` builds one order and numbers it again.

*Check:* the test `a_role_list_takes_in_nothing_above_brim` (crates/dashboard/src/layout.rs).
