# Setup made a Member role on a server that has one

Setup made a Member role with View Channels and Send Messages on every server without a main role. Where @everyone sees nothing, because members get in with a role of the server's own, that opened the server or left members with a role that sees nothing. Where verification gave a role of its own, nobody ever got the new Member role.

*Avoid:* a new Member role gets what @everyone has and no more. View and Send are added only when an older setup of Brim's emptied @everyone. Verification's own role is the main role (`sections::member_role_named`). When Brim cannot know the role, the setup stops with one thing to do (`Design::sees`).

*Check:* the tests `a_server_with_its_own_way_in_is_asked_for_its_role` and `the_role_that_verification_gives_is_the_main_role` (crates/dashboard/src/auto_setup/runs.rs).
