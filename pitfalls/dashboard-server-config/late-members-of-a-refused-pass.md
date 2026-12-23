# People who joined while Brim could give no role lost the channels

Verification was on, but Brim could give its role to nobody. The time it began stayed the old one after the repair, so people who joined after it counted as new: they got no role, lost the channels, and the time limit could remove them. They never had a way to verify.

*Avoid:* when a pass was refused and gave the role to nobody, its time begins again at the repair (`verify_pass::begin_refused`), in a setup and in the Fix. A pass that ended well keeps its time. The new pass meets people who joined with Verification on, so it leaves out who is in quarantine, whom a raid caught, and whom the website check put on hold for staff.

*Check:* the tests `members_who_joined_while_no_role_could_be_given_get_it` and `one_refused_member_holds_nobody_back` (crates/bot/src/verify/way_in_tests.rs).
