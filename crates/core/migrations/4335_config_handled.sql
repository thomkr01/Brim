-- What the bot did with each server's saved settings: the newest version whose follow-up work ran
-- (a save made while the bot was down is caught up at its start), and the verification channel
-- that has Brim's panel, so it is posted once.
CREATE TABLE config_handled (
    guild_id BIGINT PRIMARY KEY,
    version INT NOT NULL DEFAULT 0,
    verify_panel BIGINT
);

-- Servers from before this: all saves count as handled, and a verification channel in use as
-- one that has its panel (staff posted it, or the bot at the first join).
INSERT INTO config_handled (guild_id, version, verify_panel)
SELECT DISTINCT ON (guild_id) guild_id, version,
    -- CASE, because Postgres may run either side of an AND first.
    CASE WHEN config->'verification'->>'enabled' = 'true'
              AND config->'verification'->>'channel' ~ '^[0-9]{1,19}$'
              AND (config->'verification'->>'channel')::numeric <= 9223372036854775807
         THEN (config->'verification'->>'channel')::bigint END
FROM guild_config
ORDER BY guild_id, version DESC;
