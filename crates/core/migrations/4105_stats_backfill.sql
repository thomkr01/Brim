-- The counts from before the stats: `stats::backfill` fills them once from the old tables that
-- still hold rows, in batches of servers, after this migration. Only rows from before the count
-- started are added, so nothing counts twice: `step1` is when migration 4100 started the counts
-- of cases, staff actions, Join Gate and servers; `step2` is when migration 4104 (and the code of
-- the same release) started the counts of raids, nukes, giveaways and forms.
-- One row while there is work left. `after_guild` is the last server done. The backfill deletes
-- the row when it is done, so a second run adds nothing.
CREATE TABLE stat_backfill (
    one         BOOLEAN PRIMARY KEY DEFAULT true CHECK (one),
    step1       TIMESTAMPTZ NOT NULL,
    step2       TIMESTAMPTZ NOT NULL,
    after_guild BIGINT NOT NULL DEFAULT -1,
    -- The last form and answer from before the forms count, by id: an edit moves their times
    -- past `step2`. On the server 4104 and this migration run in the same start.
    forms_upto     BIGINT NOT NULL,
    responses_upto BIGINT NOT NULL
);
CREATE TRIGGER stat_read_only BEFORE INSERT OR UPDATE OR DELETE ON stat_backfill
    FOR EACH ROW EXECUTE FUNCTION stat_read_only();

WITH m AS (SELECT coalesce((SELECT installed_on FROM _sqlx_migrations WHERE version = 4100), now()) AS step1,
                  coalesce((SELECT installed_on FROM _sqlx_migrations WHERE version = 4104), now()) AS step2)
INSERT INTO stat_backfill (step1, step2, forms_upto, responses_upto)
SELECT step1, step2,
       -- 4104 ran in an earlier start: only what is older than it, by time (an edited one is lost).
       CASE WHEN step2 > now() - interval '10 minutes' THEN (SELECT coalesce(max(id), 0) FROM forms)
            ELSE (SELECT coalesce(max(id), 0) FROM forms WHERE updated_at < step2) END,
       CASE WHEN step2 > now() - interval '10 minutes' THEN (SELECT coalesce(max(id), 0) FROM form_responses)
            ELSE (SELECT coalesce(max(id), 0) FROM form_responses WHERE submitted_at < step2) END
FROM m;
