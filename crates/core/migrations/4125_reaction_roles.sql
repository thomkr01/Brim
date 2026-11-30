-- Reaction roles: a post is one message with up to 5 menus under it (`menus`, typed in
-- `reaction_roles.rs`). `message` is the post's own text (NULL: the default). `gone` is set when
-- somebody deleted the post in Discord.
CREATE TABLE reaction_posts (
    id         BIGSERIAL PRIMARY KEY,
    guild_id   BIGINT NOT NULL,
    name       TEXT NOT NULL,
    message    JSONB,
    menus      JSONB NOT NULL,
    channel_id BIGINT,
    message_id BIGINT,
    gone       BOOLEAN NOT NULL DEFAULT false
);
CREATE INDEX reaction_posts_guild ON reaction_posts (guild_id);
CREATE INDEX reaction_posts_msg ON reaction_posts (message_id) WHERE message_id IS NOT NULL;

-- Roles Brim made from the menu editor. A row goes when the role is deleted or kept for good.
CREATE TABLE rr_made_roles (
    guild_id BIGINT NOT NULL,
    role_id  BIGINT NOT NULL,
    PRIMARY KEY (guild_id, role_id)
);

-- Roles that were on a menu and are not now. Members may still hold them. A row goes when the
-- owner removes the role from its holders, or keeps it.
CREATE TABLE rr_dropped_roles (
    guild_id BIGINT NOT NULL,
    role_id  BIGINT NOT NULL,
    PRIMARY KEY (guild_id, role_id)
);

-- The roles Brim gave through a reaction, so a restart can give what it missed and take what it
-- missed back.
CREATE TABLE rr_picks (
    post_id  BIGINT NOT NULL REFERENCES reaction_posts (id) ON DELETE CASCADE,
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    role_id  BIGINT NOT NULL,
    PRIMARY KEY (post_id, user_id, role_id)
);
CREATE INDEX rr_picks_user ON rr_picks (guild_id, user_id);
