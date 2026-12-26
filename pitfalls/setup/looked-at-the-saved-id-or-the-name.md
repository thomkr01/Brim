# A setup step believed a saved id, a switch or a name

When: A setup or Fix step makes, finds, opens or skips a channel or role.
Do: Ask two questions: does the part end up on, and does the thing exist in Discord. Look for what Brim made on the whole server first. A name says nothing about who may see it.
Why: Each step asked one of the two.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### "Your channels stay open" left out the new channels

When the setup could not finish verification, its result said that the channels stay open to everyone. The new Information channels are made closed at once, and no text named them.
*Avoid:* a text about all channels is checked against the end that the plan really makes. `Plan::inside` names the new channels that only members see.
*Check:* `without_the_role_no_channel_is_hidden`.

### A second #staff-chat after the Staff category was deleted

Setup looked for #staff-chat only inside the Staff category. Discord keeps the channels of a deleted category, outside any category.

*Avoid:* before you make a channel, look for the one that Brim made (`auto_setup::made`) on the whole server. Move it only when it has no category: one in another category was put there by a person.

*Check:* the test `the_staff_channels_come_back_into_a_new_category` (crates/dashboard/src/auto_setup/runs.rs).

### Auto Setup made a golden channel that was off, and left a deleted one

Auto Setup looked only at the saved channel id. With no id it made the golden channel and turned it on, also for a server that had turned it off. With the id of a deleted channel it made nothing, and the result still listed the golden channel as a protection.

*Avoid:* a setup step asks two questions: does the part end up on, and does the channel still exist in Discord. A saved id is no proof (`sections::catch_missing`).

*Check:* the test `auto_setup_makes_the_golden_channel_only_when_it_is_missing` (sections.rs).

### Auto Setup skipped a log channel that was deleted in Discord

Auto Setup made a log channel only for a log type with no saved id. A channel that was deleted while Brim was offline kept its id in the settings, so Auto Setup and "Create a channel per log type" on the Logging page skipped it. The Overview then warned about the same channel.

*Avoid:* every step that makes log channels goes through `sections::log_channels_again`, which clears dead ids first. The Overview's Fix uses the same function.

*Check:* the test `setup_makes_deleted_log_channels_again` (sections.rs).

### Log channels stayed outside after the Logs category was deleted

Setup made the Logs category again and moved only the ticket log into it. The other log channels stayed outside, and the step that sorts loose channels moved them into Text Channels, between the channels of the members.

*Avoid:* what holds for one channel of a group holds for the group. `sections::lost_logs` names every log channel that Brim made and that has no category; the setup, its count of loose channels, the Overview row and its Fix all ask it.

*Check:* the test `a_new_logs_category_gets_its_channels_back` (crates/dashboard/src/auto_setup/runs.rs).

### Setup made a Member role on a server that has one

Setup made a Member role with View Channels and Send Messages on every server without a main role. Where @everyone sees nothing, because members get in with a role of the server's own, that opened the server or left members with a role that sees nothing. Where verification gave a role of its own, nobody ever got the new Member role.

*Avoid:* a new Member role gets what @everyone has and no more. View and Send are added only when an older setup of Brim's emptied @everyone. Verification's own role is the main role (`sections::member_role_named`). When Brim cannot know the role, the setup stops with one thing to do (`Design::sees`).

*Check:* the tests `a_server_with_its_own_way_in_is_asked_for_its_role` and `the_role_that_verification_gives_is_the_main_role` (crates/dashboard/src/auto_setup/runs.rs).

### Setup opened a closed category because of its name

Any category named Information counted as open to members by plan. One that a server kept for its staff was opened, with its synced channels.

*Avoid:* a name says nothing about who may see a channel. `Rules::load` counts Information as for members only when Brim made it, a note of Brim's or the saved layout says it was open. Else `security::closed` decides: it stays closed, setup names it, and Brim makes an Information category of its own.

*Check:* the test `an_information_category_closed_to_members_stays_closed` (crates/dashboard/src/auto_setup/runs.rs).

### The Overview called the setup's own golden channel a hole

The golden channel is open to everyone on purpose: it catches accounts that write there. On a server without a main role the lockdown check compared the channel with a rule that only fits a server with one, so the setup's own work was a red row whose Fix would close the trap.

*Avoid:* what the setup makes and what the Overview expects come from one place. A check that looks at a channel Brim makes itself takes the wanted rights from the code that makes it (`CATCH_ALLOW`).

*Check:* the test `golden_channel_is_checked_against_its_layout` (lockdown.rs).

### The server had two rules channels

Setup looked for #rules and #announcements only in its Information category, by the exact name.

*Avoid:* look at the whole server and at the plain name, and at the rules channel a Community server has picked (`channel_access::is_named`).

*Check:* the test `no_second_rules_channel_is_made` (crates/dashboard/src/auto_setup/runs.rs).
