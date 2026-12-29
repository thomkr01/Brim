-- The Sent log no longer names the member who set off a trigger: the names it holds go.
UPDATE message_sends SET detail = regexp_replace(detail, '^Answer to @.*? for “', 'Answer for “')
WHERE source = 'trigger' AND detail LIKE 'Answer to @%';
