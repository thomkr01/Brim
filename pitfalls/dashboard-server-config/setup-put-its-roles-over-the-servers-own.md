# Setup put its new roles over the roles of the server that rank higher

Setup leaves the roles that the server made where they are and puts its own right under Brim's. It did not look at what the server's roles are for. A quarantine role that the server picked, right under Brim, got Brim's roles above it: the Overview then warned "Quarantine role not right below the bot", "Move role" mended it and the next setup undid that. A new Moderators role stood above the server's own Admin role.

*Avoid:* `sections::place_roles` is the one place for the order. A picked quarantine role that stands right below Brim, by the same rule as the Overview row (`between_bot_and`), stays above Brim's roles. A staff role goes right below the lowest role of a higher level (`Staff::above`: level roles and the roles of permits with a higher rank). A rule that leaves a role where it is must ask what may stand above it.

*Check:* the tests `a_picked_quarantine_role_keeps_its_place` and `a_new_staff_role_goes_below_the_servers_own_higher_ones` (crates/dashboard/src/auto_setup/runs.rs).
