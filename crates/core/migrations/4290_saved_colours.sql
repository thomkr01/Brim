-- Colours a person saved in the colour picker, one list for each server. Only that person sees
-- and uses it. Running it twice changes nothing.
CREATE TABLE IF NOT EXISTS user_saved_colours (
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    position INT    NOT NULL,
    colour   INT    NOT NULL,
    PRIMARY KEY (guild_id, user_id, colour)
);
