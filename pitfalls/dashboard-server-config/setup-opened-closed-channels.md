# Setup opened channels that the server had closed

The rule was: a channel is for members unless Channel Setup or a layout of Brim's limited it. So a channel that only had the deny of @everyone (an archive, a vault) was opened to every member, and the Overview's Fix did the same.

*Avoid:* what members cannot see now stays closed: one rule, `security::closed`, for the setup, the Overview row, its Fix and Information. A channel is open by plan only when Brim made it (`auto_setup::made`), the saved layout has it open, or Brim opened it for a main role that was deleted since (`Made::open`). `channel_access::Rules::load` is the only place that collects these. The setup names what stays closed before it starts.

*Check:* the tests `a_channel_closed_to_members_stays_closed` (crates/dashboard/src/auto_setup/runs.rs) and `only_a_channel_brim_left_half_done_opens_again` (crates/antinuke/src/security.rs).
