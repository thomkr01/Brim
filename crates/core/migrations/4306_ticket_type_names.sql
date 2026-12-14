-- Renamed default ticket types: "Report" is now "Report a member" and "Appeal" is now "Ban appeal",
-- so they do not read like the Reports and Appeals pages. A server keeps a type it named itself.
-- A saved type list that holds the old name, and not the new one, gets the new name on every
-- config version, so a roll back keeps it too. Panels that preset the type follow. On the servers
-- whose newest version had the old name, the tickets and forms that name it follow, and the job
-- `ticket_type_rename` makes the posted panel buttons show and send the new name.
CREATE TEMP TABLE renamed_ticket_types (old TEXT, new TEXT) ON COMMIT DROP;
INSERT INTO renamed_ticket_types VALUES ('Report', 'Report a member'), ('Appeal', 'Ban appeal');

CREATE TEMP TABLE ticket_type_guilds ON COMMIT DROP AS
SELECT DISTINCT c.guild_id, r.old, r.new
FROM guild_config c
JOIN renamed_ticket_types r
  ON c.config->'tickets'->'types' @> jsonb_build_array(r.old)
 AND NOT c.config->'tickets'->'types' @> jsonb_build_array(r.new)
WHERE c.version = (SELECT max(version) FROM guild_config n WHERE n.guild_id = c.guild_id);

DO $$
DECLARE
    r RECORD;
BEGIN
    FOR r IN SELECT old, new FROM renamed_ticket_types LOOP
        UPDATE guild_config
        SET config = jsonb_set(config, '{tickets,types}', (
                SELECT jsonb_agg(CASE WHEN e = to_jsonb(r.old) THEN to_jsonb(r.new) ELSE e END
                                 ORDER BY i)
                FROM jsonb_array_elements(config->'tickets'->'types') WITH ORDINALITY AS t(e, i)))
        WHERE config->'tickets'->'types' @> jsonb_build_array(r.old)
          AND NOT config->'tickets'->'types' @> jsonb_build_array(r.new);

        UPDATE guild_config
        SET config = jsonb_set(config, '{tickets,panels}', (
                SELECT jsonb_agg(CASE WHEN p->>'kind' = r.old
                                      THEN jsonb_set(p, '{kind}', to_jsonb(r.new)) ELSE p END
                                 ORDER BY i)
                FROM jsonb_array_elements(config->'tickets'->'panels') WITH ORDINALITY AS t(p, i)))
        WHERE jsonb_typeof(config->'tickets'->'panels') = 'array'
          AND config->'tickets'->'panels' @> jsonb_build_array(jsonb_build_object('kind', r.old))
          AND config->'tickets'->'types' @> jsonb_build_array(r.new)
          AND NOT config->'tickets'->'types' @> jsonb_build_array(r.old);
    END LOOP;
END $$;

UPDATE tickets t SET kind = g.new
FROM ticket_type_guilds g
WHERE t.guild_id = g.guild_id AND t.kind = g.old;

UPDATE forms f SET body = jsonb_set(f.body, '{ticket_type}', to_jsonb(g.new))
FROM ticket_type_guilds g
WHERE f.guild_id = g.guild_id AND f.body->>'ticket_type' = g.old;

INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
SELECT guild_id, 'ticket_type_rename',
       jsonb_build_object('names', jsonb_object_agg(old, new)), now()
FROM ticket_type_guilds
GROUP BY guild_id;
