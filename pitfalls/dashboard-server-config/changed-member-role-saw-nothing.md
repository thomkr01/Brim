# Another member role was picked and saw nothing

After a setup the main role and the verification role were changed to another role. Every channel stayed with the old one, so new members saw nothing, while the Overview was green and setup said that all was on.

*Avoid:* "on" needs a look from the new member's side: `channel_access::shut_out` asks what the role that verification gives can open, also with verification on. The notes in `Made::open` count for a role that lives but is no main role any more, so a setup and the Fix (`channel_access::hand_over`) give the new role what Brim opened for the old one, and nothing else.

*Check:* the test `another_member_role_gets_what_brim_opened` (crates/dashboard/src/auto_setup/runs.rs).
