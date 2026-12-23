# Setup sent each small change alone and read Discord between them

Each step read the server, made a thing, and a later step changed it again: 129 calls on a new server, 58 of them one permission each. That used up Discord's limits, and a refusal in the middle left a server half made. The role order was sent as a last call, with places of our own count that Discord refuses on a server nobody sorted.

*Avoid:* a setup step never sends anything itself. `auto_setup::design` runs all steps on a copy of the server (`plan::planning`), which follows Discord's rules for defaults, places and synced channels. `plan::Maker` then sends only the difference: one call for each role and channel, with its final body, roles highest first. A new step is a function that uses `st.discord.call` as before; a kind of write the plan does not know is an error in the plan, never a call. What cannot work is a line in `auto_setup::blocks`, answered before the first change. A place list comes only from `brim_core::roles::order`.

*Check:* the tests `a_new_server_is_set_up_with_few_calls` (it has a ceiling on the calls, and a second run that writes nothing), `a_used_server_keeps_its_own_things` and `what_cannot_work_is_said_before_the_first_change` (crates/dashboard/src/auto_setup/runs.rs).
