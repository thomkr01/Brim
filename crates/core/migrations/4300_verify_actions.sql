-- Every verification outcome that the bot also posts to the Verification log channel, for the
-- dashboard's Verification log: passed, not verified in time, blocked at web verification, a
-- possible alt account, and roles that could not be given. Kept 30 days, at most 1000 rows per
-- server. `outcome`: passed, not_verified, blocked, alt, refused. `detail`: what the log says.
-- `same_network`: for an alt row, the members who verified from the same network. Ids are kept in
-- their own column, never in `detail`, so a data deletion finds and removes them.
CREATE TABLE verify_actions (
    id         BIGSERIAL PRIMARY KEY,
    guild_id   BIGINT NOT NULL,
    user_id    BIGINT NOT NULL,
    outcome    TEXT NOT NULL,
    detail     TEXT NOT NULL DEFAULT '',
    same_network BIGINT[] NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX verify_actions_guild ON verify_actions (guild_id, id DESC);
CREATE INDEX verify_actions_user ON verify_actions (guild_id, user_id);

CREATE FUNCTION verify_actions_cap() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM verify_actions WHERE guild_id = NEW.guild_id
        AND (created_at < now() - interval '30 days'
             OR id <= (SELECT id FROM verify_actions WHERE guild_id = NEW.guild_id
                       ORDER BY id DESC OFFSET 1000 LIMIT 1));
    RETURN NULL;
END $$;

CREATE TRIGGER verify_actions_cap AFTER INSERT ON verify_actions
    FOR EACH ROW EXECUTE FUNCTION verify_actions_cap();

-- Written by the bot only, like the Join Gate records.
CREATE TRIGGER dashboard_role_limit BEFORE INSERT OR UPDATE ON verify_actions
    FOR EACH ROW EXECUTE FUNCTION dashboard_role_limit();
