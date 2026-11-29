-- Forms count in the stats at the moment each thing happens. A trigger, because the bot and the
-- dashboard both write these rows, and the dashboard has no right to call `stat_add` itself.
-- Kinds: `form_created` (feature: application or form), `form_response` and `form_edited`
-- (feature: the way it was answered: popup, dm, web), and `form_accepted`, `form_denied`,
-- `form_withdrawn` (feature: the way it was answered).
-- Per statement, not per row: one count per server, kind and feature, so a statement that writes
-- many rows does one write of each count (a count row written once per row grows slower and slower).
-- A count never undoes the change it counts.
CREATE FUNCTION stat_form() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE r RECORD;
BEGIN
    BEGIN
        IF TG_TABLE_NAME = 'forms' THEN
            FOR r IN SELECT guild_id AS g, 'form_created' AS k, kind AS f, count(*) AS n
                     FROM new_rows GROUP BY 1, 2, 3 LOOP
                PERFORM stat_add(r.g, r.k, r.f, r.n, NULL);
            END LOOP;
        ELSIF TG_OP = 'INSERT' THEN
            FOR r IN SELECT guild_id AS g, 'form_response' AS k, via AS f, count(*) AS n
                     FROM new_rows GROUP BY 1, 2, 3 LOOP
                PERFORM stat_add(r.g, r.k, r.f, r.n, NULL);
            END LOOP;
        ELSE
            FOR r IN SELECT n.guild_id AS g,
                            CASE WHEN n.status IS DISTINCT FROM o.status THEN 'form_' || n.status
                                 ELSE 'form_edited' END AS k,
                            n.via AS f, count(*) AS n
                     FROM new_rows n JOIN old_rows o USING (id)
                     WHERE (n.status IS DISTINCT FROM o.status AND n.status IN ('accepted', 'denied', 'withdrawn'))
                        OR (n.status = o.status AND n.submitted_at IS DISTINCT FROM o.submitted_at)
                     GROUP BY 1, 2, 3 LOOP
                PERFORM stat_add(r.g, r.k, r.f, r.n, NULL);
            END LOOP;
        END IF;
    EXCEPTION WHEN OTHERS THEN
        RAISE WARNING 'stats: forms not counted: %', SQLERRM;
    END;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION stat_form() FROM PUBLIC;
CREATE TRIGGER stat_form AFTER INSERT ON forms
    REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION stat_form();
CREATE TRIGGER stat_form_response AFTER INSERT ON form_responses
    REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION stat_form();
CREATE TRIGGER stat_form_decision AFTER UPDATE ON form_responses
    REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION stat_form();
