-- The result of the last run of scripts/backup.sh (the daily database backup, DEPLOY.md section 8).
-- One row. The script on the host writes it as the database owner; the bot and the dashboard only
-- read it, so the Overview can tell when the off-site copy is late. It holds times and a fixed
-- word for the problem: no file name, bucket, key or error text.
CREATE TABLE db_backup_status (
    id       BOOLEAN PRIMARY KEY DEFAULT true CHECK (id),
    ran_at   TIMESTAMPTZ NOT NULL,
    -- The last time a copy was saved on the server, and the last time one reached the off-site remote.
    local_at TIMESTAMPTZ,
    off_at   TIMESTAMPTZ,
    -- The off-site copy was set up at the last run (RCLONE_REMOTE set).
    off_on   BOOLEAN NOT NULL DEFAULT false,
    -- none, dump_failed, not_encrypted, upload_failed, restore_test_failed
    problem  TEXT NOT NULL DEFAULT 'none' CHECK (problem IN ('none', 'dump_failed', 'not_encrypted', 'upload_failed', 'restore_test_failed'))
);
