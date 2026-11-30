-- Roles Brim took from a member who is not verified yet, when they came from Discord's join
-- questions. They are given back at verification. `asked_at` is the last "verify first" DM.
CREATE TABLE rr_held_roles (
    guild_id BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    roles    BIGINT[] NOT NULL,
    asked_at TIMESTAMPTZ,
    held_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, user_id)
);
