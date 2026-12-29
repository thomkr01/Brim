# Two processes sent the same kind of message in two ways

When: The dashboard needs Discord work that the bot does too, or you reuse a send helper.
Do: Queue a job for the bot. The code is in `brim_core::msgsend`. Check what else the helper does, such as a delete time for answers.
Why: A copy of the send code misses later fixes, and a shared helper brings rules that do not fit.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### A server that deletes replies deleted the staff note of a ticket.

The note went out with the send helper of ticket answers, which queues the delete that "delete replies" asks for. In a DM ticket the note was then in no place at all. *Avoid:* a message that is itself the record is posted without the delete time (`tickets::send_files`; `send` adds it). Test: `delete_replies_leaves_a_ticket_note`.

### Answers of settings commands stayed when the server deletes replies.

Settings commands had their own send, and it read only the command's own delete setting. *Avoid:* every answer of a prefix command goes through `reply::send_answer`. Test: `a_settings_answer_is_deleted_as_the_server_says`.

### Two processes posted saved messages, each with its own copy of the send code.

The dashboard ran schedules, trigger answers, sticky reposts, `/tag` posts, giveaway plans and the dead-button grey-out, while the bot queued the work and posted everything else. A fix in one send path did not reach the other, the dashboard's own Discord client had its own rate limits, and an e2e run with no bot still saw posts. *Avoid:* one send path in `brim_core::msgsend` (behind the `Rest` trait) and one runner in the bot (`crates/bot/src/msgrun/`), on the bot's one rate limiter. The dashboard only saves and queues; its manual Send uses the same send path. A new kind of message that posts by itself is one more step in the `msgrun` loop, never a dashboard task.
