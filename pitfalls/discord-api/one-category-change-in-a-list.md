# A list of channel places changed two categories

Discord takes one change of `parent_id` in one `PATCH /guilds/{id}/channels` list and refuses the whole list for a second one. A Channel Setup push that moved two channels to other categories stopped there, with its earlier steps done.
*Avoid:* `push/channels.rs::place_steps`: each category change but the last in a list of its own, then one list with every place. A new sender of such a list goes into `PLACES` in `tools/make-check.mjs` with its reason.
*Check:* `a_position_list_changes_one_category`.
