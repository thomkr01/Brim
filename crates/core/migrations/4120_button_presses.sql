-- Presses of buttons that count (`count` on a private answer button): one row for each member,
-- copy of a message and button place. A second press takes the row back. The rows of a copy go
-- when the copy leaves the Sent log. `slot` is row * 5 + button.
CREATE TABLE button_presses (
    send_id  BIGINT   NOT NULL REFERENCES message_sends (id) ON DELETE CASCADE,
    slot     SMALLINT NOT NULL,
    user_id  BIGINT   NOT NULL,
    pressed  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (send_id, slot, user_id)
);
