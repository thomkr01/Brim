# The time limit removed members who could not verify

The time limit looked only at the member. When Brim could give no verification role, or the channel or the Verify button was deleted, every new member was kicked on time, and after three times banned for 7 days. The delete event was the only thing that made a channel again: one deleted while the bot was down stayed gone, and nothing listened for the message.
*Avoid:* before a member is punished for something they did not do, look if they could do it. `verify.rs::no_way_in` is the one check: it makes the button or the channel again, starts the limits again, tells staff once and notes why for the Overview (`config_handled.verify_closed`). An event alone repairs nothing that happened while the bot was down: look at the start too (`verify/panel.rs::at_start`).
*Check:* `no_role_to_give_removes_nobody_and_is_told_once`, `a_deleted_button_removes_nobody_and_comes_back`, `a_channel_deleted_while_down_is_made_again`.
