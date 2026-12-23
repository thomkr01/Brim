-- Why the grant of the verification roles to the members already here cannot go on: every role is
-- unsafe or above Brim's own. Kept so the staff are told once and not at every hourly look.
-- NULL: nothing stands in its way. Additive.
ALTER TABLE verify_started ADD COLUMN refused TEXT;
