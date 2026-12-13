-- The bot writes here when an event's own channel refused a post and the event went to the feed's
-- channel instead: channel id (text) to the reason. The Overview reads it, so a channel Brim cannot
-- post in shows a row without a call to Discord. A good post to that channel, or a save of the
-- feed, clears the entry.
ALTER TABLE feeds ADD COLUMN route_errors JSONB NOT NULL DEFAULT '{}';
