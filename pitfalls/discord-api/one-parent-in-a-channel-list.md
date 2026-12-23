# A channel list that moves two channels to a category is refused whole

`PATCH /guilds/{guild}/channels` takes one new `parent_id` in a list. With two or more Discord answers 400, code 40009, and moves nothing. Setup sent all its moves as one list, so a server with two loose channels kept them where they were.

*Avoid:* `channel_access::send_moves` sends each new category alone and all places in one list. A setup run gives a channel its category in the one `PATCH /channels/{id}` that also sets its permissions (`plan.rs`).

*Check:* the tests `loose_channels_go_into_text_and_voice_categories` (channel_access.rs) and `a_used_server_keeps_its_own_things` (crates/dashboard/src/auto_setup/runs.rs).
