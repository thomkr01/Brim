-- A data deletion keeps only what blocks a person (Raider List, blacklists, Ban Sync), and there
-- the Discord ID becomes a stand-in: a negative number made from a keyed hash of the ID. The key
-- comes from FORMS_KEY and is never in the database, so a copy of the database cannot tell who
-- the person was. This table lists the stand-ins in use, so the bot checks one index when someone
-- arrives. When that person comes back to a server or acts again, Brim puts their ID back
-- (`persondata::return_person`) and sets `returned_at` on their done requests, so the hourly
-- pass does not hash them again. No guild_id column: a server purge keeps the rows.
CREATE TABLE IF NOT EXISTS hashed_people (
    stand_in BIGINT PRIMARY KEY CHECK (stand_in < 0),
    at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
ALTER TABLE data_requests ADD COLUMN IF NOT EXISTS returned_at TIMESTAMPTZ;

-- Puts the person's ID back into their kept rows (`persondata::return_person`). Security definer,
-- because the dashboard's role may not change `raider_evidence`. Takes only a stand-in that is
-- listed in `hashed_people`, so a caller cannot move other rows. A kept row that clashes with a
-- newer row of the same person goes.
CREATE OR REPLACE FUNCTION return_person(real_id BIGINT, code BIGINT) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE n BIGINT := 0; c BIGINT;
BEGIN
    IF real_id <= 0 OR code >= 0 THEN RETURN 0; END IF;
    DELETE FROM hashed_people WHERE stand_in = code;
    IF NOT FOUND THEN RETURN 0; END IF;
    DELETE FROM raiders h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM raiders r WHERE r.user_id = real_id);
    UPDATE raiders SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM raider_evidence h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM raider_evidence r
        WHERE r.user_id = real_id AND r.source_guild IS NOT DISTINCT FROM h.source_guild AND r.kind = h.kind
          AND r.ref IS NOT DISTINCT FROM h.ref);
    UPDATE raider_evidence SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM raider_actions h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM raider_actions r WHERE r.user_id = real_id AND r.guild_id = h.guild_id);
    UPDATE raider_actions SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM raider_allow h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM raider_allow r WHERE r.user_id = real_id AND r.guild_id = h.guild_id);
    UPDATE raider_allow SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM appeal_blacklist h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM appeal_blacklist r WHERE r.user_id = real_id AND r.guild_id = h.guild_id);
    UPDATE appeal_blacklist SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM report_blacklist h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM report_blacklist r WHERE r.user_id = real_id AND r.guild_id = h.guild_id);
    UPDATE report_blacklist SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    DELETE FROM ban_sync_links h WHERE h.user_id = code AND EXISTS (SELECT 1 FROM ban_sync_links r
        WHERE r.user_id = real_id AND r.guild_id = h.guild_id AND r.source_guild = h.source_guild);
    UPDATE ban_sync_links SET user_id = real_id WHERE user_id = code; GET DIAGNOSTICS c = ROW_COUNT; n := n + c;
    UPDATE data_requests SET returned_at = now()
     WHERE user_id = real_id AND kind = 'delete' AND status = 'done' AND returned_at IS NULL;
    RETURN n;
END $$;
