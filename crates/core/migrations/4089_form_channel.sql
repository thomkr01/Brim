-- A channel for a form that opens later. The choice (none, a picked channel, or a channel Brim
-- makes) is in `body.channel`. These columns are what Brim did about it.
-- `channel_id`: the channel in use. `channel_made`: Brim made it, so Brim removes it when the form
-- closes. `channel_panel`: the message of Brim's panel in `channel_id`. `channel_issue`: why Brim
-- could not do it, shown in the Forms list.
ALTER TABLE forms
    ADD COLUMN channel_id    BIGINT,
    ADD COLUMN channel_made  BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN channel_panel BIGINT,
    ADD COLUMN channel_issue TEXT;
