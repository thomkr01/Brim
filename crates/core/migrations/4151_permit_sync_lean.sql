-- Permit sync no longer pages every member. It needs two saved facts per server.
-- `permit_strip`: ids taken off a permit, Extra Owner or Trusted Admin list since the last sync.
-- They may still hold the role, so the sync looks them up by id. A database trigger fills it,
-- so every writer is covered (dashboard, bot, a leaver).
CREATE TABLE permit_strip (
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    PRIMARY KEY (guild_id, user_id)
);

CREATE FUNCTION permit_strip_note() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    -- A server erasure deletes every table: it must not note anyone.
    IF current_setting('brim.erasing', true) = 'on' THEN
        RETURN NULL;
    END IF;
    INSERT INTO permit_strip (guild_id, user_id) VALUES (OLD.guild_id, OLD.user_id)
        ON CONFLICT DO NOTHING;
    RETURN NULL;
END $$;

CREATE TRIGGER permit_strip_note AFTER DELETE ON permit_members
    FOR EACH ROW EXECUTE FUNCTION permit_strip_note();
CREATE TRIGGER permit_strip_note AFTER DELETE ON extra_owners
    FOR EACH ROW EXECUTE FUNCTION permit_strip_note();
CREATE TRIGGER permit_strip_note AFTER DELETE ON trusted_admins
    FOR EACH ROW EXECUTE FUNCTION permit_strip_note();

-- Set by a full sync of a big server. `entry_id`: the newest audit log entry it dealt with, so the
-- next sync reads only newer role changes. `members`: the server's size then, to tell if paging
-- the members would cost fewer requests than the lean way.
CREATE TABLE permit_audit_seen (
    guild_id BIGINT PRIMARY KEY,
    entry_id BIGINT NOT NULL,
    members  BIGINT NOT NULL
);
