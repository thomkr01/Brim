# New members did not see the verification channel

Setup and the Overview Fix took every permission from @everyone. A verification channel the server picked itself was visible only through those permissions, so new members no longer saw it and were removed at their time limit. The check before a removal looked for the button, not for who sees it.

*Avoid:* a step that empties @everyone first gives it View Channel and Read Message History in the verification channel (`channel_access::open_door`), and stops when Discord refuses that. The check before a removal asks what the member needs, by Discord's rule: the role, the button and the sight of the channel (`verify/panel.rs::in_sight`).

*Check:* `a_picked_verification_channel_stays_open_to_new_members` (runs.rs), `a_channel_new_members_do_not_see_removes_nobody` (way_in_tests.rs).
