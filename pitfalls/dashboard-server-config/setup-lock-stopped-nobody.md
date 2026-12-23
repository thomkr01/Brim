# After setup a lockdown stopped nobody

A lock takes writing from the main roles. Setup made the Member role with no permissions and left them all on @everyone, so the lock had nothing to take and every member could still write. The Overview showed it only after the setup.

*Avoid:* setup moves what @everyone may do to the Member role that Brim made, with the same function as the Overview's Fix (`ops::everyone_to_main`), and takes it from @everyone last, after the members have the role. Mention @everyone goes to nobody; a role that only copied it loses it too, or it would count as a dangerous role from then on. For a main role the owner picked, setup changes nothing and `left` has a button to the Overview. While verification is off no Member role is made: a main role that nobody has would leave the lock with nothing to do as well.

*Check:* the test `after_setup_a_lock_stops_members` (crates/dashboard/src/auto_setup/runs.rs) applies the plan of a lock and counts by Discord's rule who can write. It also finds no red row on the Overview.
