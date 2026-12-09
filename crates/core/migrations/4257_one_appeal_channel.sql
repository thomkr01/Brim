-- One appeal channel: the Appeals page's setting. A Logging route for appeals moves there when the
-- Appeals page has no channel, and the route goes.
UPDATE guild_config
SET config = jsonb_set(config, '{appeals}',
    (CASE WHEN jsonb_typeof(config->'appeals') = 'object' THEN config->'appeals' ELSE '{}'::jsonb END)
    || jsonb_build_object('channel', config->'logging'->'routes'->'appeal'))
WHERE jsonb_typeof(config->'logging'->'routes'->'appeal') = 'string'
  AND coalesce(config->'appeals'->>'channel', '') = '';
UPDATE guild_config
SET config = config #- '{logging,routes,appeal}'
WHERE jsonb_typeof(config->'logging'->'routes') = 'object'
  AND config->'logging'->'routes' ? 'appeal';
