-- The session cookie moves from `sid` to `__Host-sid` on https. The sessions open at the update keep
-- their old cookie until they end (at most 7 days), so nobody is logged out or sent in a loop. Only
-- these rows may be read from the old name: a newer session planted as `sid` by a sibling subdomain
-- is refused.
ALTER TABLE dash_session ADD COLUMN old_cookie BOOLEAN NOT NULL DEFAULT false;
UPDATE dash_session SET old_cookie = true;
