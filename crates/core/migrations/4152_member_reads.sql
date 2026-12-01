-- A daily read of a server's whole member list (sticky roles, the name logs) keeps its state here,
-- not in memory: when the last read ended, and where a read that did not end stopped. So a restart
-- does not read every member of every server again, and a failed read goes on after its last
-- finished page. Additive: an older binary ignores the table. `purge_guild` deletes the rows of a
-- removed server (it covers every table with a `guild_id` column).
CREATE TABLE member_reads (
    guild_id   BIGINT NOT NULL,
    kind       TEXT NOT NULL,
    done_at    TIMESTAMPTZ,
    started_at TIMESTAMPTZ NOT NULL,
    after      BIGINT,
    PRIMARY KEY (guild_id, kind)
);
