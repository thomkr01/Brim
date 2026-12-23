# A wait of hours was cut to one hour

Discord can hold a kind of call for many hours, for example new channels. Brim kept at most one hour of it, called again too early, and the page could not say when the setup goes on.

*Avoid:* keep the time that Discord names (up to two days), and say it: `auto_setup::heartbeat` writes the time of a wait over one hour as text.

*Check:* the test `a_long_wait_names_its_end` (crates/dashboard/src/auto_setup/runs.rs).
