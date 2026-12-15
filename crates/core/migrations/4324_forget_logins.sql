-- A data deletion ends the person's dashboard logins and 2FA. The bot's role may not write the
-- login tables, so the bot's delete job calls this function, and the dashboard calls it too.
-- `keep` is the bot owner who approved the delete: their own 2FA stays. `keep_sid` is the login
-- of the web page that asked for the delete, so the page can show the result; it deletes that
-- login itself once it has shown it.
CREATE FUNCTION forget_logins(uid BIGINT, keep BIGINT, keep_sid TEXT) RETURNS VOID
LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
    DELETE FROM dash_session WHERE user_id = uid AND id IS DISTINCT FROM keep_sid;
    DELETE FROM dash_totp WHERE user_id = uid AND user_id IS DISTINCT FROM keep;
$$;
REVOKE ALL ON FUNCTION forget_logins(BIGINT, BIGINT, TEXT) FROM PUBLIC;
