-- The Join Raid ID flag has its own switch now (`joinraid.id_flag`), and an empty minimum is the
-- default 4. Before, a minimum saved empty turned the ID flag off. Such a config gets the switch
-- off, on every config version, so a roll back keeps it too. Configs without an empty minimum
-- need no switch: the bot and the page read a missing switch as on.
UPDATE guild_config
SET config = jsonb_set(config, '{joinraid,id_flag}', 'false'::jsonb)
WHERE jsonb_typeof(config->'joinraid') = 'object'
  AND config->'joinraid' ? 'id_flag_min'
  AND jsonb_typeof(config->'joinraid'->'id_flag_min') = 'null'
  AND NOT config->'joinraid' ? 'id_flag';
