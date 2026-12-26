# A retry sent or made a thing a second time

When: A call that posts or makes something can lose its answer.
Do: A job's message gets its nonce from `pace::once`. Before a create, save a mark that finds the thing again.
Why: No answer does not mean "not done".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A message was sent twice after a lost answer

The job of the setup message tries again when Discord does not answer, but the message may stand there already.
*Avoid:* a message of a job gets its nonce by itself (`pace::once` in `scheduler.rs::settle`), also when only the time in it is new. A message with files has none. Outside a job, a message that may be sent again and must stand once goes out with a `nonce` of its own and `enforce_nonce`. For a few minutes Discord then answers with the message that is there. Later tries can still make a second one.
*Check:* `the_setup_message_goes_to_the_owner_once_per_join`, `a_job_that_runs_again_does_not_post_twice`.

### A retry made a second #server-locked

Discord made the channel, but its answer was lost. The step ran again and made another one, and the unlock deleted only the one whose id it knew.

*Avoid:* before a call that makes something, save a mark that finds it again (`Snapshot::notice_since`, the newest channel id from before). A retry looks for a newer one first, and the clean-up looks once more while the mark is there. A name is no proof: only a channel that the audit log names Brim for is taken or deleted (`notices`).

*Check:* the test `a_lost_answer_leaves_no_second_notice` (crates/bot/src/lockdown/exact_tests.rs), with `lose_at` of the mock.
