# Two processes sent the same kind of message in two ways

When: The dashboard needs Discord work that the bot does too.
Do: Queue a job for the bot. The code is in `brim_core::msgsend`.
Why: A copy of the send code misses later fixes.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### Answers of settings commands stayed when the server deletes replies.

Settings commands had their own send, and it read only the command's own delete setting. *Avoid:* every answer of a prefix command goes through `reply::send_answer`. Test: `a_settings_answer_is_deleted_as_the_server_says`.

### Two processes posted saved messages, each with its own copy of the send code.

The dashboard ran schedules, trigger answers, sticky reposts, `/tag` posts, giveaway plans and the dead-button grey-out, while the bot queued the work and posted everything else. A fix in one send path did not reach the other, the dashboard's own Discord client had its own rate limits, and an e2e run with no bot still saw posts. *Avoid:* one send path in `brim_core::msgsend` (behind the `Rest` trait) and one runner in the bot (`crates/bot/src/msgrun/`), on the bot's one rate limiter. The dashboard only saves and queues; its manual Send uses the same send path. A new kind of message that posts by itself is one more step in the `msgrun` loop, never a dashboard task.
