-- One count across every copy of Brim (owner decision 2026-11-29). Each copy sends its finished
-- days of `stat_daily_all` (numbers only) once a day to the count Worker (`tools/count-worker`).
-- Nothing here holds a server, member, staff or bot id.

-- This copy's own random install id, made on the first send. A restore brings the same one back,
-- so a restored copy is the same install and nothing counts twice.
CREATE TABLE count_install (
    one          BOOLEAN PRIMARY KEY DEFAULT true CHECK (one),
    id           BYTEA NOT NULL CHECK (length(id) = 16),
    made_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_sent_at TIMESTAMPTZ,
    -- The last page sent, so the bot owner can see exactly what left this copy.
    last_body    JSONB
);

-- The install secret proves later sends come from the same copy. Its own schema: the dashboard
-- and MCP roles have no right on it, also after an older image grants every table of `public`.
CREATE SCHEMA count_private;
REVOKE ALL ON SCHEMA count_private FROM PUBLIC;
CREATE TABLE count_private.install_secret (
    one    BOOLEAN PRIMARY KEY DEFAULT true CHECK (one),
    secret BYTEA NOT NULL CHECK (length(secret) = 32)
);

-- The days the Worker accepted, with a hash of their rows: a later send has only changed days.
CREATE TABLE count_sent (
    day  DATE PRIMARY KEY,
    hash BYTEA NOT NULL
);

-- Only the bot writes them; the dashboard reads the install row (db::set_dashboard_role).
CREATE TRIGGER stat_read_only BEFORE INSERT OR UPDATE OR DELETE ON count_install
    FOR EACH ROW EXECUTE FUNCTION stat_read_only();
CREATE TRIGGER stat_read_only BEFORE INSERT OR UPDATE OR DELETE ON count_sent
    FOR EACH ROW EXECUTE FUNCTION stat_read_only();

-- On the owner's main copy only: the totals of the other copies, read from the Worker each hour.
-- `grp` keeps verified copies (signed with the owner's host key) and other copies apart.
CREATE TABLE count_mirror (
    grp     TEXT NOT NULL CHECK (grp IN ('verified', 'other')),
    day     DATE NOT NULL,
    kind    TEXT NOT NULL,
    feature TEXT NOT NULL,
    n       BIGINT NOT NULL,
    servers BIGINT NOT NULL,
    PRIMARY KEY (grp, day, kind, feature)
);
CREATE INDEX count_mirror_day ON count_mirror (day);

-- Where the next read from the Worker starts: the Worker's cursor, as it gave it.
CREATE TABLE count_pull (
    one   BOOLEAN PRIMARY KEY DEFAULT true CHECK (one),
    after TEXT NOT NULL CHECK (length(after) <= 400)
);
