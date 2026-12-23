# A log channel made by a Fix was closed to the staff

The Fix "Create channel" made the log channels in a private category that only Brim and the owner could see. The setup gives the staff their access in a later step of its own, and the Fix had no such step.

*Avoid:* what makes a private channel for the staff also lets them in. The Fixes that make log channels end with `ops::staff_in`, which is the step of the setup (`channel_access::staff_access`).

*Check:* the test `a_new_log_channel_lets_the_staff_in` (runs.rs).
