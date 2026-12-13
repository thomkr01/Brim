-- A GitHub or GitLab feed may post some event types in another channel. `routes` maps an event
-- type (`feedhooks::TOGGLES`) to a channel id, both as text. An event type with no entry posts in
-- the feed's channel. The dashboard sets `feed_events.channel_id` when it queues an event, so the
-- route in force at that time is the one that posts.
ALTER TABLE feeds ADD COLUMN routes JSONB NOT NULL DEFAULT '{}';
ALTER TABLE feed_events ADD COLUMN channel_id BIGINT;
