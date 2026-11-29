-- The graph cards of a statistics page (owner decision 2026-11-29: Trusted Admins and above change
-- them, every staff member sees them). One small row per server; `guild_id` 0 is the page of the
-- bot owner. The name `guild_id` makes `purge_guild` delete a server's row with the server.
-- `cards` holds only choices (card fields, order, hidden premade cards): no member data, and it
-- is no setting of the server, so it stays out of the config history. The dashboard writes it,
-- after its own level check; the size is capped here too.
CREATE TABLE stat_layout (
    guild_id   BIGINT PRIMARY KEY,
    cards      JSONB NOT NULL CHECK (jsonb_typeof(cards) = 'object' AND pg_column_size(cards) <= 8192),
    changed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
