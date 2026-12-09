-- Where Brim posted each report log, so a dismiss or reopen on the dashboard edits that post too.
-- Empty for reports from before this change.
ALTER TABLE reports ADD COLUMN IF NOT EXISTS log_channel_id BIGINT;
ALTER TABLE reports ADD COLUMN IF NOT EXISTS log_message_id BIGINT;
