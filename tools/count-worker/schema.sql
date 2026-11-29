-- The one count of every copy of Brim. Run once in the D1 console (DEPLOY.md "Shared counts").
-- Every row is numbers only: no server, member, staff or bot id, no text.

-- One row per install. `id` is the random install id a copy made for itself.
CREATE TABLE IF NOT EXISTS installs (
  id TEXT PRIMARY KEY,
  secret_hash TEXT NOT NULL,
  -- 'verified' (signed with a host key of the owner) or 'other'. Set by the first send.
  grp TEXT NOT NULL,
  -- The name of the host key that signed, for verified installs.
  key_name TEXT,
  first_at INTEGER NOT NULL,
  last_at INTEGER NOT NULL,
  version TEXT NOT NULL,
  servers_now INTEGER NOT NULL DEFAULT 0,
  -- Why the install is held out of its total; NULL when it counts.
  held TEXT,
  -- Reasons the owner let pass with "Count", as a JSON list: they never hold it again.
  passed TEXT NOT NULL DEFAULT '[]',
  -- 1 for the owner's main copy: its own dashboard counts it from its own database.
  own INTEGER NOT NULL DEFAULT 0,
  -- Pages in the current hour, for the send limit.
  hour INTEGER NOT NULL DEFAULT 0,
  pages INTEGER NOT NULL DEFAULT 0
);

-- The numbers of each install per day, as the copy last sent them (set, never added).
CREATE TABLE IF NOT EXISTS rows (
  install TEXT NOT NULL,
  day TEXT NOT NULL,
  kind TEXT NOT NULL,
  feature TEXT NOT NULL,
  n INTEGER NOT NULL,
  servers INTEGER NOT NULL,
  PRIMARY KEY (install, day, kind, feature)
);

-- The sum of the counted installs per group and day. `changed` lets the owner's dashboard read
-- only what changed since its last read.
CREATE TABLE IF NOT EXISTS totals (
  grp TEXT NOT NULL,
  day TEXT NOT NULL,
  kind TEXT NOT NULL,
  feature TEXT NOT NULL,
  n INTEGER NOT NULL,
  servers INTEGER NOT NULL,
  changed INTEGER NOT NULL,
  PRIMARY KEY (grp, day, kind, feature)
);
CREATE INDEX IF NOT EXISTS totals_changed ON totals (changed);

-- Installs the owner dropped: refused for good.
CREATE TABLE IF NOT EXISTS dropped (id TEXT PRIMARY KEY);

-- Small counters, for example the first sends of a day.
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v INTEGER NOT NULL);
