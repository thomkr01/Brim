-- A job that is due when it is queued tells the workers at once (NOTIFY `jobs`, payload: its kind),
-- from the bot and from the dashboard, which write the same table. A worker does not wait for its
-- next tick; the tick stays as the fallback and for jobs that are due later. Additive: an older
-- binary ignores the signal.
CREATE FUNCTION scheduled_jobs_wake() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.run_at <= now() THEN
        PERFORM pg_notify('jobs', NEW.kind);
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER scheduled_jobs_wake AFTER INSERT ON scheduled_jobs
    FOR EACH ROW EXECUTE FUNCTION scheduled_jobs_wake();
