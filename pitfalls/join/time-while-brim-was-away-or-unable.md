# A time limit or a raid was judged with the wrong time

When: Code judges joins, limits or raids over time, also after a gap.
Do: Use the state at the time of the event. Time in which Brim was down, or the member could not verify, does not count. A catch-up begins at Brim's `joined_at` and joins with the live counts.
Why: The clock went on while nothing could be done.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, joins and verification.

## Cases

### A limit that was judged only at its end

The limit to verify looked at the end whether the member could verify at that moment. A break that came and went inside the limit (a lock, a quarantine, a hidden channel, a setup, a lost connection) was not seen, so a member with a few seconds of real time was removed. Each fix added one more question at the end, and the next break was missed again. Other faults came from rows: a limit given back as a second row acted at the old time after a crash, and a Discord error at the last look ended the job, so that member had no limit any more.
*Avoid:* a rule about a whole period needs the moment it began. The job holds `from`, since when nothing stood in the way, and each event that breaks the rule moves it (`verify/limit.rs`: `again`, `on_member_update`, `stood_still`). The end compares now with `from` and looks at each condition once more. A read that fails starts the limit again. A new thing that can stop a member adds its row to the table test first.
*Check:* the table in `verify/limit_tests.rs`: each break at the start, in the middle, over the end and after the claim, and in each case the removal comes in the end.

### A lock judged a join from before it

The joins that Brim missed run through every join step later. The join lock was read as it was at that time, so a member who joined before staff locked the server was kicked or banned by a lock that was not there yet.

*Avoid:* a step that runs late asks for the state at the time of the event. `lockdown::join_lock` takes the time of a missed join: the lock counts when it was on then, or when the raid it was made in had begun.

*Check:* `a_later_join_lock_does_not_judge_an_earlier_join`.

### A raid over the edge of a gap was not one raid

The joins made while Brim was offline or not connected had a raid count of their own. A raid with half its joins in the gap was not found, the raiders of a gap in a raid stayed, and a raid found in the gap was over for the live joins. Root cause: two detectors for one stream of joins, and neither knew the other. The check of the gap also waited for the end of the raid.
*Avoid:* the detector of a gap starts from the live one (`RaidDetector::for_gap`), made before the next live join drops the older ones (`joingate::note_gap`). Live joins go to both (`seen_live`), and what the gap finds goes back (`learn`). A raid that one of them knows is never started again by the other.
*Check:* `a_raid_over_the_edge_of_a_gap_is_found` and `a_gap_in_a_raid_belongs_to_that_raid` (join.rs), `a_raid_goes_on_over_a_gap` (lifecycle_tests.rs).

### A time limit ran for members who could not verify

One question, "could this member press the button all this time?", was answered for the server only. A member in a real quarantine was kicked, and banned the third time. A limit that the worker had claimed acted after another job moved it, because a claimed row is not read again. A role of another bot that shows the channel was not seen, so the channel was called closed. And while a shard had no connection to Discord, the limits ran on.
*Avoid:* only `verify/limit.rs::judge` decides who may be removed, and the rule stands at the top of that file. A job that is claimed together with others reads its row again before it does what cannot be undone (`limit::unmoved`), and its row is moved, never copied (`limit::put`). A limit that is moved or made longer is never ended as done. The breaks inside a limit: `a-limit-judged-only-at-its-end.md`.
*Check:* the table in `verify/limit_tests.rs`, `a_limit_taken_with_the_others_starts_again_too`, `a_role_given_at_the_join_can_show_the_channel`, `a_longer_limit_keeps_the_ones_that_run`, `a_new_session_names_the_gap`.

### Members who joined before Brim was in the server were judged

Brim was added to a server after a restart, or added back, and the check of the joins it missed kicked and banned people who had joined while Brim was not in that server. Root cause: the check began at the time Brim was last online, and that says nothing about one server. Its end was read after slow work, so joins that came live were counted twice.
*Avoid:* a catch-up never begins before `joined_at` of the GuildCreate, and its end is the time of the event, read before the first await.
*Check:* `joins_from_before_brim_was_in_the_server_are_not_judged` (lifecycle_tests.rs).

### One server was away while the connection stood

Discord can say that one server is not available (`GuildDelete` with `unavailable: true`) while the shard stays connected. Members of that server could not press Verify, but only a lost connection stopped the time limits, so they were removed for time they did not have. Nobody looked at who joined meanwhile.

*Avoid:* a server counts as there only from its own `GuildCreate`. `gap::lost` answers for the shard and for the server, also between the start of a session and the server's event. When it is back, `limit::server_back` starts its limits again and `joingate::queue_missed_joins` looks at the joins.

*Check:* `one_server_is_away` (gap.rs) and the `Unavailable` rows of the table in `verify/limit_tests.rs`.

### People who joined while Brim could give no role lost the channels

Verification was on, but Brim could give its role to nobody. The time it began stayed the old one after the repair, so people who joined after it counted as new: they got no role, lost the channels, and the time limit could remove them. They never had a way to verify.

*Avoid:* when a pass was refused and gave the role to nobody, its time begins again at the repair (`verify_pass::begin_refused`), in a setup and in the Fix. A pass that ended well keeps its time. The new pass meets people who joined with Verification on, so it leaves out who is in quarantine, whom a raid caught, and whom the website check put on hold for staff.

*Check:* the tests `members_who_joined_while_no_role_could_be_given_get_it` and `one_refused_member_holds_nobody_back` (crates/bot/src/verify/way_in_tests.rs).

### The time limit removed members who could not verify

The time limit looked only at the member. When Brim could give no verification role, or the channel or the Verify button was deleted, every new member was kicked on time, and after three times banned for 7 days. The delete event was the only thing that made a channel again: one deleted while the bot was down stayed gone, and nothing listened for the message.
*Avoid:* before a member is punished for something they did not do, look if they could do it. `verify.rs::no_way_in` is the one check: it makes the button or the channel again, starts the limits again, tells staff once and notes why for the Overview (`config_handled.verify_closed`). An event alone repairs nothing that happened while the bot was down: look at the start too (`verify/panel.rs::at_start`).
*Check:* `no_role_to_give_removes_nobody_and_is_told_once`, `a_deleted_button_removes_nobody_and_comes_back`, `a_channel_deleted_while_down_is_made_again`.

### The time the bot was down counted as time to verify

A time limit is a job with a clock time. The bot was down for an hour, nobody could press Verify, and at the start every limit that ran out meanwhile kicked its member at once.
*Avoid:* a limit on what a person must do with the bot starts again when the bot was down. `verify/limit.rs::after_downtime` does this for all of these jobs before the first job runs.
*Check:* `time_without_a_connection_does_not_count`, and the restart rows of the table in `verify/limit_tests.rs`.
