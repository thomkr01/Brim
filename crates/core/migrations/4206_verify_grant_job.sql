-- The first verification grant runs as a heavy job with a saved place (S14), and roles added to
-- verification later go to the members who verified already (owner decision 2026-12-09, Q41).
-- `roles`: the role ids the last grant gave; `on_at`: when verification was first turned on, so
-- members who joined after it verify for themselves.
ALTER TABLE verify_started ADD COLUMN roles BIGINT[], ADD COLUMN on_at TIMESTAMPTZ;

-- Servers granted already: the roles as the bot reads them now (verification's own, else the main
-- roles).
UPDATE verify_started s
SET roles = ARRAY(
    SELECT DISTINCT r::bigint FROM jsonb_array_elements_text(
        CASE WHEN jsonb_typeof(c.config->'verification'->'roles') = 'array'
                  AND jsonb_array_length(c.config->'verification'->'roles') > 0
             THEN c.config->'verification'->'roles'
             WHEN jsonb_typeof(c.config->'lockdown'->'main_roles') = 'array'
             THEN c.config->'lockdown'->'main_roles'
             ELSE '[]'::jsonb END) AS r
    -- CASE, because Postgres may run either side of an AND first; a number past BIGINT is skipped.
    WHERE CASE WHEN r ~ '^[0-9]{1,19}$' THEN r::numeric <= 9223372036854775807 ELSE false END
    ORDER BY 1)
FROM (SELECT DISTINCT ON (guild_id) guild_id, config FROM guild_config
      ORDER BY guild_id, version DESC) c
WHERE c.guild_id = s.guild_id AND s.granted;

-- Servers not granted yet: the first try's start, else now. Who joined after it verifies.
UPDATE verify_started SET on_at = coalesce(claimed_at, now()) WHERE NOT granted AND on_at IS NULL;
