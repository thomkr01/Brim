# A message was sent twice after a lost answer

The job of the setup message tries again when Discord does not answer, but the message may stand there already.
*Avoid:* a message of a job gets its nonce by itself (`pace::once` in `scheduler.rs::settle`), also when only the time in it is new. A message with files has none. Outside a job, a message that may be sent again and must stand once goes out with a `nonce` of its own and `enforce_nonce`. For a few minutes Discord then answers with the message that is there. Later tries can still make a second one.
*Check:* `the_setup_message_goes_to_the_owner_once_per_join`, `a_job_that_runs_again_does_not_post_twice`.
