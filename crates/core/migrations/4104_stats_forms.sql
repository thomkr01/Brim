-- Forms count in the stats at the moment each thing happens. A trigger, because the bot and the
-- dashboard both write these rows, and the dashboard has no right to call `stat_add` itself.
-- Kinds: `form_created` (feature: application or form), `form_response` and `form_edited`
-- (feature: the way it was answered: popup, dm, web), and `form_accepted`, `form_denied`,
-- `form_withdrawn` (feature: the way it was answered). A count never undoes the change it counts.
CREATE FUNCTION stat_form() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE k TEXT; f TEXT;
BEGIN
    IF TG_TABLE_NAME = 'forms' THEN
        k := 'form_created'; f := NEW.kind;
    ELSIF TG_OP = 'INSERT' THEN
        k := 'form_response'; f := NEW.via;
    ELSIF NEW.status IS DISTINCT FROM OLD.status AND NEW.status IN ('accepted', 'denied', 'withdrawn') THEN
        k := 'form_' || NEW.status; f := NEW.via;
    ELSIF NEW.status = OLD.status AND NEW.submitted_at IS DISTINCT FROM OLD.submitted_at THEN
        k := 'form_edited'; f := NEW.via;
    ELSE
        RETURN NULL;
    END IF;
    BEGIN
        PERFORM stat_add(NEW.guild_id, k, f, 1, NULL);
    EXCEPTION WHEN OTHERS THEN
        RAISE WARNING 'stats: % not counted: %', k, SQLERRM;
    END;
    RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION stat_form() FROM PUBLIC;
CREATE TRIGGER stat_form AFTER INSERT ON forms
    FOR EACH ROW EXECUTE FUNCTION stat_form();
CREATE TRIGGER stat_form_response AFTER INSERT OR UPDATE OF status, submitted_at ON form_responses
    FOR EACH ROW EXECUTE FUNCTION stat_form();
