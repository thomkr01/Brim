-- The Community module (giveaways, forms, reaction roles, sticky roles). The same rule as
-- `sections::move_community`, on every version, as 4205 does:
-- 1) Sticky roles move from `misc` to their own section `sticky_roles` (`enabled`, `never`).
-- 2) Messages off stopped giveaways and reaction roles; now Community does. A server with Messages
--    off gets Community off, unless sticky roles are on: then Community stays on and giveaways
--    and reaction roles go off. So every server keeps what ran.
UPDATE guild_config
SET config = jsonb_set(config #- '{misc,sticky_roles}' #- '{misc,sticky_never}', '{sticky_roles}',
    CASE WHEN jsonb_typeof(config->'sticky_roles') = 'object' THEN config->'sticky_roles' ELSE '{}' END
    || jsonb_strip_nulls(jsonb_build_object('enabled', config->'misc'->'sticky_roles',
                                            'never', config->'misc'->'sticky_never')))
WHERE config->'misc' ? 'sticky_roles' OR config->'misc' ? 'sticky_never';

UPDATE guild_config
SET config = jsonb_set(config, '{modules,community}',
    to_jsonb(coalesce(config->'sticky_roles'->'enabled' = 'true', false)))
WHERE config->'modules'->'messages' = 'false' AND NOT config->'modules' ? 'community';

UPDATE guild_config
SET config = jsonb_set(config, '{giveaways,enabled}', 'false')
WHERE config->'modules'->'messages' = 'false' AND config->'modules'->'community' = 'true'
  AND config->'giveaways'->'enabled' = 'true';

UPDATE guild_config
SET config = jsonb_set(config, '{reaction_roles,enabled}', 'false')
WHERE config->'modules'->'messages' = 'false' AND config->'modules'->'community' = 'true'
  AND config->'reaction_roles'->'enabled' = 'true';
