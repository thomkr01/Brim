-- The picked Config changes channel gets only the changes that can weaken the server now. Each
-- server that has one is told once, in that channel (the bot's `change_log::notice`).
INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
SELECT guild_id, 'change_log_notice', '{}', now()
FROM (SELECT DISTINCT ON (guild_id) guild_id, config FROM guild_config
      ORDER BY guild_id, version DESC) c
WHERE coalesce(config->'logging'->>'config_changes', '') <> '';
