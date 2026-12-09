-- MCP hardening.

-- Every MCP read leaves a line, also a read of no one server (the log, the server list, the status and
-- the Raider List): those lines have no server.
ALTER TABLE mcp_reads ALTER COLUMN guild_id DROP NOT NULL;

-- A token from the MCP tokens page works for 90 days (owner decision 2026-12-09). Tokens made before
-- this get 90 days from now.
ALTER TABLE mcp_tokens ADD COLUMN expires_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '90 days';

-- An older MCP image still asks this one: it must refuse an expired token too.
CREATE OR REPLACE FUNCTION mcp_token_name(hash BYTEA) RETURNS TEXT
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
    AS $$ SELECT name FROM public.mcp_tokens WHERE token_hash = hash AND revoked_at IS NULL AND expires_at > now() $$;

-- The MCP server's token check. It also sets "last used" (at most once a minute), so a stolen token that
-- only reads does not look unused. The MCP role calls it in a read-write transaction.
CREATE FUNCTION mcp_token_use(hash BYTEA) RETURNS TEXT
    LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
    AS $$
    WITH t AS (SELECT id, name FROM public.mcp_tokens
               WHERE token_hash = hash AND revoked_at IS NULL AND expires_at > now()),
         u AS (UPDATE public.mcp_tokens m SET last_used_at = now() FROM t
               WHERE m.id = t.id AND (m.last_used_at IS NULL OR m.last_used_at < now() - interval '1 minute'))
    SELECT name FROM t $$;
REVOKE ALL ON FUNCTION mcp_token_use(BYTEA) FROM PUBLIC;

-- The owner of the Discord application, written by the bot. MCP OAuth logins count only while
-- MCP_OWNER_ID is this user, so a change of application owner ends the old owner's AI logins.
CREATE TABLE app_owner (
    one BOOLEAN PRIMARY KEY DEFAULT true CHECK (one),
    user_id BIGINT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- Closed to the dashboard and the bot's own role at once: a running older dashboard must not
-- write it before the next role setup narrows its grants.
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'brim_dashboard') THEN
        REVOKE INSERT, UPDATE, DELETE ON app_owner FROM brim_dashboard;
    END IF;
END $$;
