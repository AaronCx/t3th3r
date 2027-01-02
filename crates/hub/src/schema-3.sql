-- The tokens of a day as somebody else counts them. A row with 0 is a counted day. Without a row nobody counted.
CREATE TABLE token_days(
  source TEXT NOT NULL,                -- 'claude_code' or 'codex'
  node INTEGER NOT NULL,               -- the machine, or 0 for a whole account
  day TEXT NOT NULL,                   -- such as 2026-12-31, by the calendar of the source
  model TEXT NOT NULL,                 -- '' if the source does not say it, and for a day with 0
  tokens INTEGER NOT NULL,             -- all of them
  -- Its parts, if the source says them. The first one is without the next two.
  tokens_in INTEGER, tokens_cached INTEGER, tokens_cache_new INTEGER, tokens_out INTEGER,
  read_ms INTEGER NOT NULL,            -- the clock of the hub
  PRIMARY KEY(source, node, day, model)) STRICT, WITHOUT ROWID;
