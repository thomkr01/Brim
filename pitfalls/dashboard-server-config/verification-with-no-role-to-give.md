# Verification went on with no role to give

The Overview's "Turn on" for verification only set the switch. With no main role, or one that Brim may not give, new members solved the captcha and still could not get in. The other way round, a server without verification got a red row for its missing main role, and the Fix made a Member role that nobody needed.

*Avoid:* a switch that shuts people out asks first whether they can get in. `ops::may_verify` decides with the same rule as the bot (`give_role::Know`); without a role the row leads to the setup, and the route refuses. The main role row is a fault only while something needs the role (`security::main_roles`).

*Check:* the tests `verification_is_not_turned_on_without_a_role_to_give` (runs.rs), `with_verification_off_no_member_role_is_made` (ops.rs) and `setup_rows_follow_permits_whitelist_and_bot_role` (security.rs).
