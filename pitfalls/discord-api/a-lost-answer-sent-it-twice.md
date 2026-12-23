# A message was sent twice after a lost answer

The job of the setup message tries again when Discord does not answer, but the message may stand there already.
*Avoid:* a message that a job may send again and that must stand once goes out with a `nonce` of its own and `enforce_nonce`. For a few minutes Discord then answers with the message that is there. Later tries can still make a second one.
*Check:* `the_setup_message_goes_to_the_owner_once_per_join`.
