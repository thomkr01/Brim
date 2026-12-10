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

-- One step for 2), only where Community is not set yet, so a server that has it keeps its parts.
UPDATE guild_config
SET config = CASE WHEN coalesce(config->'sticky_roles'->'enabled' = 'true', false)
    THEN jsonb_set(config, '{modules,community}', 'true')
        || CASE WHEN config->'giveaways'->'enabled' = 'true'
            THEN jsonb_build_object('giveaways', jsonb_set(config->'giveaways', '{enabled}', 'false'))
            ELSE '{}' END
        || CASE WHEN config->'reaction_roles'->'enabled' = 'true'
            THEN jsonb_build_object('reaction_roles', jsonb_set(config->'reaction_roles', '{enabled}', 'false'))
            ELSE '{}' END
    ELSE jsonb_set(config, '{modules,community}', 'false') END
WHERE config->'modules'->'messages' = 'false' AND NOT config->'modules' ? 'community';
