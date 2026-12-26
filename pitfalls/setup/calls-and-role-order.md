# A setup sent small calls, or placed roles wrongly

When: A setup step sends a call to Discord or moves a role.
Do: Steps change the plan only (`auto_setup::design`). `sections::place_roles` is the one place for the order. Look in what is saved before you read all members.
Why: Each step was written alone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### Each setup read all members of the server

To take over a role that looks like Brim's, the setup must know that no member holds it. It read up to 20 pages of members for that on every run, also when the role was the one that Brim had saved.

*Avoid:* look first in what is saved: the picked quarantine role and the roles in `auto_setup::made` are Brim's own. Read the members only when none of them is there.

*Check:* the end of the test `a_new_server_is_set_up_with_few_calls` (crates/dashboard/src/auto_setup/runs.rs): a second run reads no members.

### Setup put its new roles over the roles of the server that rank higher

Setup leaves the roles that the server made where they are and puts its own right under Brim's. It did not look at what the server's roles are for. A quarantine role that the server picked, right under Brim, got Brim's roles above it: the Overview then warned "Quarantine role not right below the bot", "Move role" mended it and the next setup undid that. A new Moderators role stood above the server's own Admin role.

*Avoid:* `sections::place_roles` is the one place for the order. A picked quarantine role that stands right below Brim, by the same rule as the Overview row (`between_bot_and`), stays above Brim's roles. A staff role goes right below the lowest role of a higher level (`Staff::above`: level roles and the roles of permits with a higher rank). A rule that leaves a role where it is must ask what may stand above it.

*Check:* the tests `a_picked_quarantine_role_keeps_its_place` and `a_new_staff_role_goes_below_the_servers_own_higher_ones` (crates/dashboard/src/auto_setup/runs.rs).

### Setup sent each small change alone and read Discord between them

Each step read the server, made a thing, and a later step changed it again: 129 calls on a new server, 58 of them one permission each. That used up Discord's limits, and a refusal in the middle left a server half made. The role order was sent as a last call, with places of our own count that Discord refuses on a server nobody sorted.

*Avoid:* a setup step never sends anything itself. `auto_setup::design` runs all steps on a copy of the server (`plan::planning`), which follows Discord's rules for defaults, places and synced channels. `plan::Maker` then sends only the difference: one call for each role and channel, with its final body, roles highest first. A new step is a function that uses `st.discord.call` as before; a kind of write the plan does not know is an error in the plan, never a call. What cannot work is a line in `auto_setup::blocks`, answered before the first change. A place list comes only from `brim_core::roles::order`.

*Check:* the tests `a_new_server_is_set_up_with_few_calls` (it has a ceiling on the calls, and a second run that writes nothing), `a_used_server_keeps_its_own_things` and `what_cannot_work_is_said_before_the_first_change` (crates/dashboard/src/auto_setup/runs.rs).
