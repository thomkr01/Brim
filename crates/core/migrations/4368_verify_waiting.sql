-- Members who joined and must still verify, with a time limit or without: a goodbye does not go to
-- someone who never passed. A row goes when they pass or leave, when verification is turned off,
-- and after 30 days at the latest.
CREATE TABLE verify_waiting (
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, user_id)
);
