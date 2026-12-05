-- Queued Channel Setup push: the copy of the draft the bot sends (job `channel_push`), who pressed
-- last, the time of the oldest 2FA check of the people whose changes it holds (the push starts
-- within an hour of it), and the state the page shows. Additive: an older binary ignores them.
ALTER TABLE channel_drafts
    ADD COLUMN IF NOT EXISTS pushing JSONB,
    ADD COLUMN IF NOT EXISTS pushing_by BIGINT,
    ADD COLUMN IF NOT EXISTS pushing_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS push_state JSONB;
