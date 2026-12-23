# The time the bot was down counted as time to verify

A time limit is a job with a clock time. The bot was down for an hour, nobody could press Verify, and at the start every limit that ran out meanwhile kicked its member at once.
*Avoid:* a limit on what a person must do with the bot stands still while the bot is down. `verify.rs::after_downtime` moves these jobs by the time since `bot_seen`, before the first job runs, and sets `bot_seen` in the same transaction, so a second start does not add it again.
*Check:* `downtime_does_not_count`.
