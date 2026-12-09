-- Problems of the whole bot, not of one server: a link list that did not load, the image model
-- that did not load. The bot writes a row while the problem lasts and deletes it after. The
-- Overview shows it to each server that has the part on. No server or member data.
CREATE TABLE bot_noted (
    what   TEXT PRIMARY KEY,
    detail TEXT NOT NULL DEFAULT '',
    at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
