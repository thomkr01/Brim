# A channel of one main role was opened to the other

"A main role sees it" counted as "it is for members". With the main roles Crew and VIP, a channel that let in only VIP was opened to Crew: by the standard set, and after VIP was deleted by the notes and by the saved layout.

*Avoid:* a channel is for members only when every main role sees it. `auto_setup::open_to` notes only those, `Rules::load` asks the same of the saved layout with the main roles of that time, and `standard_overwrites` leaves a channel alone that lets in only some main roles and that Brim did not open.

*Check:* the test `a_channel_of_one_main_role_is_not_handed_to_the_other` (crates/dashboard/src/auto_setup/runs.rs).
