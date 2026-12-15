-- A server layout file waiting to be loaded, and the report of the last load. One row per server.
-- The dashboard writes the file and queues the bot's `backup_load` job with `layout: true`; the
-- bot loads it, writes `report` and empties `file`. `mode`: `add` keeps what the file does not
-- have, `match` also deletes it. `parts`: the optional parts the owner chose. No person is stored:
-- the job carries who started it. `purge_guild` deletes the row of a removed server.
CREATE TABLE layout_imports (
    guild_id   BIGINT PRIMARY KEY,
    file       JSONB,
    mode       TEXT NOT NULL CHECK (mode IN ('add', 'match')),
    parts      JSONB NOT NULL DEFAULT '{}',
    state      TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'failed')),
    backup_id  BIGINT,
    report     JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
