-- Only the port so far.
CREATE TABLE settings(name TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
CREATE TABLE nodes(
  id INTEGER PRIMARY KEY, node_id TEXT NOT NULL UNIQUE, name TEXT NOT NULL UNIQUE) STRICT;
-- One token for each paired machine. A token or a code is only here as its SHA-256.
CREATE TABLE credentials(
  hash BLOB PRIMARY KEY, role TEXT NOT NULL,
  node INTEGER REFERENCES nodes(id), address TEXT) STRICT, WITHOUT ROWID;
CREATE TABLE pair_codes(
  hash BLOB PRIMARY KEY, role TEXT NOT NULL, expires INTEGER NOT NULL,
  wrong INTEGER NOT NULL DEFAULT 0) STRICT, WITHOUT ROWID;
-- One metric of one machine.
CREATE TABLE series(
  id INTEGER PRIMARY KEY, node INTEGER NOT NULL REFERENCES nodes(id),
  metric TEXT NOT NULL,
  gpu TEXT NOT NULL,                   -- '' without a GPU
  source TEXT NOT NULL, unit TEXT NOT NULL, status TEXT NOT NULL,
  UNIQUE(node, metric, gpu, source, unit, status)) STRICT;
-- When each machine took samples. The key also tells a repeated bucket from a new one.
CREATE TABLE buckets(
  node INTEGER NOT NULL REFERENCES nodes(id), run_id TEXT NOT NULL,
  first_seq INTEGER NOT NULL, last_seq INTEGER NOT NULL, n INTEGER NOT NULL,
  t INTEGER NOT NULL,                  -- its slot in p10, Unix seconds
  first_ms INTEGER NOT NULL,           -- hub time of the first sample, late by the delay of its request
  first_boot_ms INTEGER NOT NULL, last_boot_ms INTEGER NOT NULL,
  first_awake_ms INTEGER NOT NULL, last_awake_ms INTEGER NOT NULL,
  max_step_ms INTEGER NOT NULL, max_wake_step_ms INTEGER NOT NULL,
  paused_ms INTEGER NOT NULL,
  PRIMARY KEY(node, run_id, first_seq)) STRICT, WITHOUT ROWID;
CREATE INDEX buckets_by_time ON buckets(node, first_ms);
-- The history: one row for each series and slot, first of 10 seconds and then of 5 minutes.
CREATE TABLE p10(
  t INTEGER NOT NULL, series INTEGER NOT NULL, n INTEGER NOT NULL,
  sum REAL NOT NULL, lo REAL NOT NULL, hi REAL NOT NULL,
  PRIMARY KEY(t, series)) STRICT, WITHOUT ROWID;
CREATE TABLE p300(
  t INTEGER NOT NULL, series INTEGER NOT NULL, n INTEGER NOT NULL,
  sum REAL NOT NULL, lo REAL NOT NULL, hi REAL NOT NULL,
  PRIMARY KEY(t, series)) STRICT, WITHOUT ROWID;
