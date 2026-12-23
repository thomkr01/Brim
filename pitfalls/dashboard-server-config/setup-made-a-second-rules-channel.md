# The server had two rules channels

Setup looked for #rules and #announcements only in its Information category, by the exact name.

*Avoid:* look at the whole server and at the plain name, and at the rules channel a Community server has picked (`channel_access::is_named`).

*Check:* the test `no_second_rules_channel_is_made` (crates/dashboard/src/auto_setup/runs.rs).
