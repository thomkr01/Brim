-- The waits that Discord asked the bot or the dashboard for. Both use one token, so each keeps to
-- the waits of the other. `kind`: the kind of call with no member or message id
-- (`GET guilds/1/channels`), or `all` for every call. `bucket`: Discord's name of the limit.
-- `answers`: button answers wait too. A row ends with its time; the bot deletes old rows each hour.
CREATE TABLE discord_waits (
    kind    TEXT PRIMARY KEY,
    bucket  TEXT NOT NULL,
    answers BOOLEAN NOT NULL,
    until   TIMESTAMPTZ NOT NULL
);
