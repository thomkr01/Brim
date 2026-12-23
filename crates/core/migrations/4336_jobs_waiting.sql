-- A job that failed and waits for its next try. `locked_until` holds both the lease of a running
-- job and this wait, so a new ask for the same work could not tell them apart and made a second
-- job. Additive: an older binary leaves it false and reads the row as before.
ALTER TABLE scheduled_jobs ADD COLUMN waiting BOOLEAN NOT NULL DEFAULT false;
