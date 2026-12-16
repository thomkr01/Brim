-- A dashboard 2FA reset with a Rescue Key (dashboard `secure.rs`): one row per user. Step 1 holds the
-- new authenticator secret (sealed) for the session that checked the key, for 10 minutes; step 2
-- replaces the 2FA with it and clears the secret. `day` and `resets` count today's resets (at most 3).
CREATE TABLE dash_totp_reset (
    user_id    BIGINT PRIMARY KEY,
    session_id TEXT,
    guild_id   BIGINT,
    secret     TEXT,
    made_at    TIMESTAMPTZ,
    day        DATE NOT NULL DEFAULT current_date,
    resets     INT NOT NULL DEFAULT 0
);

-- A data deletion also ends a 2FA reset of the person (4324 did not have the table).
CREATE OR REPLACE FUNCTION forget_logins(uid BIGINT, keep BIGINT, keep_sid TEXT) RETURNS VOID
LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    DELETE FROM dash_session WHERE user_id = uid AND id IS DISTINCT FROM keep_sid;
    DELETE FROM dash_totp WHERE user_id = uid AND user_id IS DISTINCT FROM keep;
    DELETE FROM dash_totp_reset WHERE user_id = uid AND user_id IS DISTINCT FROM keep;
$$;
