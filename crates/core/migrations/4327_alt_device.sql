-- The alt account finder's device check: a keyed hash of a code the verify page makes from the
-- device (kind 'device'). Kept like the other hashes: while the member is in the server.
ALTER TABLE verify_ips DROP CONSTRAINT IF EXISTS verify_ips_kind_check;
ALTER TABLE verify_ips ADD CONSTRAINT verify_ips_kind_check CHECK (kind IN ('net', 'browser', 'device'));
