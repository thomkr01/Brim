-- Forms in Discord: a pop-up chain remembers which questions the member saw and when it began,
-- and a response keeps the ticket that was opened for it.
ALTER TABLE form_drafts
    ADD COLUMN seen       TEXT NOT NULL DEFAULT '',
    ADD COLUMN started_at TIMESTAMPTZ NOT NULL DEFAULT now();

-- `ticket_number` is the number of a row in `tickets` of the same server. `ticket_note` is why
-- the ticket was not opened.
-- `review_channel` is where the review post (`review_msg`) is, so a later change of the form's
-- review channel does not lose old posts.
ALTER TABLE form_responses
    ADD COLUMN review_channel BIGINT,
    ADD COLUMN ticket_number INT,
    ADD COLUMN ticket_note   TEXT;

-- Responses that wait for a review post: one job for each response counts them.
CREATE INDEX form_responses_waiting ON form_responses (form_id) WHERE review_msg IS NULL;
