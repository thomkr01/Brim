-- The accounts that count towards panic mode (a quarantined nuker, or with `heat` a heat trip),
-- kept for a restart: the count lived only in memory, so two nukers caught before a restart and a
-- third after it never started panic mode (B6). Read back at startup (`seed_windows`), deleted
-- when panic mode starts and after a day (the longest panic window). Additive: an older binary
-- ignores the table. `purge_guild` deletes the rows of a removed server.
CREATE TABLE panic_hits (
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    heat     BOOLEAN NOT NULL,
    at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX panic_hits_guild ON panic_hits (guild_id, heat);
