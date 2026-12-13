-- The message that holds a temporary channel's panel buttons, so Brim can edit them when the
-- channel's state changes.
ALTER TABLE temp_voice_channels ADD COLUMN panel_msg BIGINT;
