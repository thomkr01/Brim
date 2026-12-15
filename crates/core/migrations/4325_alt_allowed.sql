-- "Not an alt": staff mark two members the alt account finder matched as two real people (a family
-- on one network, a shared computer). The pair never matches again in that server. The lower user
-- ID is `user_id`, so a pair has one row. A data request of either member deletes the row; a leave
-- of either member too, and a server purge.
CREATE TABLE alt_allowed (
    guild_id   BIGINT NOT NULL,
    user_id    BIGINT NOT NULL,
    other_id   BIGINT NOT NULL,
    added_by   BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, user_id, other_id),
    CHECK (user_id < other_id)
);
CREATE INDEX alt_allowed_other ON alt_allowed (guild_id, other_id);
