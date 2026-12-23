# After setup a lockdown stopped nobody

A lock took writing from the main roles alone. While @everyone may write too, or nobody holds the main role yet, every member could still write. The Overview showed it only after the setup.

*Avoid:* a lock takes writing from the main roles and from @everyone while it has it, and the unlock puts both back (`lockdown::locked_roles`, for the server, blind and channel lock and the check). A lock of one channel denies @everyone only where it may write, because that deny reaches staff and bots too. Setup still moves what @everyone may do to the Member role that Brim made (`ops::everyone_to_main`), and takes it from @everyone last, after the members have the role. Mention @everyone goes to nobody; a role that only copied it loses it too. A main role the owner picked is not changed.

*Check:* the tests `a_lock_takes_writing_from_everyone_beside_the_main_roles` (crates/automod/src/lockdown.rs) and `after_setup_a_lock_stops_members` (crates/dashboard/src/auto_setup/runs.rs), which counts by Discord's rule who can write.
