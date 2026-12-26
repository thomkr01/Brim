# A channel list was refused because two channels changed category

When: Code sends a list of channel places.
Do: Use `channel_access::send_moves` or `place_steps`. One list changes one category at most.
Why: Discord refuses the whole list.
Check: `tools/make-check.mjs` in CI job `check` allows the list only in named functions.
Seen: Discord calls.

## Cases

### A channel list that moves two channels to a category is refused whole

`PATCH /guilds/{guild}/channels` takes one new `parent_id` in a list. With two or more Discord answers 400, code 40009, and moves nothing. Setup sent all its moves as one list, so a server with two loose channels kept them where they were.

*Avoid:* `channel_access::send_moves` sends each new category alone and all places in one list. A setup run gives a channel its category in the one `PATCH /channels/{id}` that also sets its permissions (`plan.rs`).

*Check:* the tests `loose_channels_go_into_text_and_voice_categories` (channel_access.rs) and `a_used_server_keeps_its_own_things` (crates/dashboard/src/auto_setup/runs.rs).

### A list of channel places changed two categories

Discord takes one change of `parent_id` in one `PATCH /guilds/{id}/channels` list and refuses the whole list for a second one. A Channel Setup push that moved two channels to other categories stopped there, with its earlier steps done.
*Avoid:* `push/channels.rs::place_steps`: each category change but the last in a list of its own, then one list with every place. A new sender of such a list goes into `PLACES` in `tools/make-check.mjs` with its reason.
*Check:* `a_position_list_changes_one_category`.
