-- When a job was queued. Secure my account cancels the Discord work the pressing account queued in
-- the last hours; rows from before this count as queued now.
ALTER TABLE scheduled_jobs ADD COLUMN queued_at TIMESTAMPTZ NOT NULL DEFAULT now();
-- A job Secure my account undid while it was claimed (running, or waiting for its next try): no
-- claim takes it again, and the next claim after its lease deletes it.
ALTER TABLE scheduled_jobs ADD COLUMN undone BOOLEAN NOT NULL DEFAULT false;
CREATE INDEX scheduled_jobs_undone ON scheduled_jobs (id) WHERE undone;
