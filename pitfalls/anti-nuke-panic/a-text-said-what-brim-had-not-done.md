# A text said what Brim had not done

Three texts came from the plan and not from the facts. "Panic Mode Triggered" said that Brim locks the server also with that switch off. The Lockdown page said that invites are paused after Discord had ended the pause (24 hours). A lock that hides the server said nothing about a channel that stayed visible, because a lock of its own holds it.

*Avoid:* a text about a switch asks the switch (`triggered_log(locks)`), a text about Discord's state reads that state (`invites_paused` in crates/dashboard/src/lockdown.rs), and a step that a lock leaves out is named in the log (`Plan::visible`).

*Check:* the tests `every_panic_log_reads_as_before` (crates/bot/src/d4_texts_tests.rs), `a_lock_shows_the_invite_pause_only_while_it_lasts` (crates/dashboard/src/lockdown.rs) and `a_lock_names_the_channels_it_leaves_visible` (crates/bot/src/lockdown/exact_tests.rs).
