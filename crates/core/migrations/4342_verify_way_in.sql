-- The message with the Verify button (`verify_panel` is its channel), so Brim sees that this one
-- was deleted and posts it again. NULL: posted before this, looked for once. And why nobody can
-- verify now, in words for staff: told once, shown on the Overview, NULL when members can verify.
-- Additive.
ALTER TABLE config_handled
    ADD COLUMN verify_panel_message BIGINT,
    ADD COLUMN verify_closed TEXT;
