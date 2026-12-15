-- Alt account finder: web verification compares a keyed hash of the network and, when the server
-- turns it on, of a random id the verify page keeps in the browser. `kind` says which. A row is kept
-- while the member is in the server. When they leave, the bot sets `left_at`; when the server bans
-- them, `banned`, so the hash of a banned member stays for the ban evasion mark until the ban is
-- lifted. The hourly prune deletes rows an hour after a leave that is not a ban, and the rows of a
-- server that turned the finder off. A data request deletes a member's rows.
ALTER TABLE verify_ips
    ADD COLUMN kind TEXT NOT NULL DEFAULT 'net' CHECK (kind IN ('net', 'browser')),
    ADD COLUMN left_at TIMESTAMPTZ,
    ADD COLUMN banned BOOLEAN NOT NULL DEFAULT false;
