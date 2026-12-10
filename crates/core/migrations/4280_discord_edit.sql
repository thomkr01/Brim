-- Edit in Discord: a person with the level for it edits channels and categories in Discord for a
-- set time, then saves or discards the work on the dashboard. One row per server. `state`: `on`
-- while the time runs, `ended` when the time is up or it was ended with changes not saved yet,
-- `done` after Save or Discard (or an end with nothing changed). `touched` are the channel ids the
-- starter made, changed or deleted in Discord while it was on (500 at most); `made` the ones of
-- them the starter made (only these are new: Save sets their access, Discard deletes them).
-- `ends_at` is set to the end time when it ends early. `role_id` is Brim's
-- role with only Manage Channels, made once and kept; `role_held` is true while the starter still
-- holds it. `layout_version`: the saved layout when the mode started.
-- `purge_guild` deletes the row of a removed server.
CREATE TABLE discord_edit (
    guild_id       BIGINT PRIMARY KEY,
    started_by     BIGINT NOT NULL,
    started_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    ends_at        TIMESTAMPTZ NOT NULL,
    state          TEXT NOT NULL CHECK (state IN ('on', 'ended', 'done')),
    ended_why      TEXT,
    touched        BIGINT[] NOT NULL DEFAULT '{}',
    made           BIGINT[] NOT NULL DEFAULT '{}',
    role_id        BIGINT,
    role_held      BOOLEAN NOT NULL DEFAULT false,
    layout_version INT
);
