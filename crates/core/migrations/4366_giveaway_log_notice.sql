-- What was done with giveaways shows on the History page and is not posted any more. A server that
-- picked a channel for the giveaway logs is told once, in that channel.
INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
SELECT guild_id, 'change_log_notice', '{"giveaway": true}', now()
FROM (SELECT DISTINCT ON (guild_id) guild_id, config FROM guild_config
      ORDER BY guild_id, version DESC) c
WHERE coalesce(config->'logging'->'routes'->>'giveaway', '') <> '';

-- The edited texts of the logs that are gone.
DELETE FROM bot_messages WHERE key IN ('log.giveaway.giveaway_started', 'log.giveaway.giveaway_cancelled',
                                       'log.giveaway.giveaway_rerolled', 'log.giveaway.giveaway_edited');
DELETE FROM bot_messages_undo WHERE key IN ('log.giveaway.giveaway_started', 'log.giveaway.giveaway_cancelled',
                                            'log.giveaway.giveaway_rerolled', 'log.giveaway.giveaway_edited');
