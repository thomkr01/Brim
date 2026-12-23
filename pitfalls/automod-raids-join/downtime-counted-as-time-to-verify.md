# The time the bot was down counted as time to verify

A time limit is a job with a clock time. The bot was down for an hour, nobody could press Verify, and at the start every limit that ran out meanwhile kicked its member at once.
*Avoid:* a limit on what a person must do with the bot starts again when the bot was down. `verify/limit.rs::after_downtime` does this for all of these jobs before the first job runs.
*Check:* `time_without_a_connection_does_not_count`, and the restart rows of the table in `verify/limit_tests.rs`.
