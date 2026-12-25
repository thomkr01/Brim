# A retry made a second #server-locked

Discord made the channel, but its answer was lost. The step ran again and made another one, and the unlock deleted only the one whose id it knew.

*Avoid:* before a call that makes something, save a mark that finds it again (`Snapshot::notice_since`, the newest channel id from before). A retry looks for a newer one first, and the clean-up looks once more while the mark is there. A name is no proof: only a channel that the audit log names Brim for is taken or deleted (`notices`).

*Check:* the test `a_lost_answer_leaves_no_second_notice` (crates/bot/src/lockdown/exact_tests.rs), with `lose_at` of the mock.
