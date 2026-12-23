# A blank server waited for a role that nobody needs

The pass that gives the members here the Member role ran on every server, also with only the owner and bots in it. A role that Brim could not give made it fail and start again without end, for nobody.

*Avoid:* ask first who would lose a channel without the role: not the owner of the server, no bot, nobody with Administrator (`verify_pass::loses`). The member count of the server answers it for a blank one (`verify_pass::alone`); one page of members is read only when it can matter. With nobody the pass is marked as done (`verify_pass::nobody`), so no later sweep asks for it.

*Check:* the tests `on_a_blank_server_nobody_is_given_a_role` (crates/dashboard/src/auto_setup/runs.rs) and `nobody_is_given_a_role_on_a_server_with_nobody_to_shut_out` (crates/bot/src/verify/way_in_tests.rs).
