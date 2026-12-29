CREATE TABLE IF NOT EXISTS runs (
  id            TEXT PRIMARY KEY,           -- uuidv7
  origin        TEXT CHECK (origin IS NULL OR json_valid(origin)),
  launch        BLOB UNIQUE CHECK ((launch IS NULL) = (origin IS NULL) AND length(launch) = 16),
  agent         TEXT NOT NULL,              -- Agent::name
  model         TEXT NOT NULL,
  completion    TEXT CHECK (completion IS NULL OR json_valid(completion)), -- NULL while running
  input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd      REAL    NOT NULL DEFAULT 0,
  turns         INTEGER NOT NULL DEFAULT 0 CHECK (turns BETWEEN 0 AND 4294967295),  -- model turns so far; a resumed run keeps counting
  title         TEXT,                       -- a model's short name for the run, once written
  publication   TEXT CHECK(publication IS NULL OR json_valid(publication)),
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL
) STRICT;
-- An accepted personal session has no agent key. Reservations have no origin.
CREATE INDEX IF NOT EXISTS runs_by_owner ON runs (json_extract(origin, '$.agent'), id) WHERE origin IS NOT NULL;
CREATE INDEX IF NOT EXISTS sessions_by_activity ON runs (updated_at DESC, id DESC) WHERE origin IS NOT NULL;
CREATE INDEX IF NOT EXISTS interrupted_sessions ON runs (id)
  WHERE origin IS NOT NULL AND completion = '{"status":"interrupted"}';

-- kind: message, or
--   context: a context rewrite by `plugin`; the transcript restarts after it
--   plugin:  a record `plugin` keeps with the run; never in the transcript
CREATE TABLE IF NOT EXISTS messages (
  run_id     TEXT    NOT NULL REFERENCES runs (id),
  seq        INTEGER NOT NULL,
  kind       TEXT    NOT NULL CHECK (kind IN ('message', 'context', 'plugin')),
  plugin     TEXT,                          -- the plugin of a context or plugin entry
  body       TEXT    NOT NULL CHECK (json_valid(body)),
  created_at TEXT    NOT NULL,
  CHECK ((kind = 'message') = (plugin IS NULL)),
  PRIMARY KEY (run_id, seq)
) STRICT;

-- What each plugin charged to a run, part of the run's own totals: the
-- usage of its side requests (a decider check, a summary).
CREATE TABLE IF NOT EXISTS plugin_costs (
  run_id        TEXT    NOT NULL REFERENCES runs (id),
  plugin        TEXT    NOT NULL,
  input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd      REAL    NOT NULL DEFAULT 0,
  PRIMARY KEY (run_id, plugin)
) STRICT;

-- What a plugin's host half spent on the person's model outside any run
-- (ADR 0044), one row per request, and when: its own, in no run's totals.
CREATE TABLE IF NOT EXISTS plugin_usage (
  plugin        TEXT    NOT NULL,
  at            TEXT    NOT NULL,
  input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd      REAL    NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS plugin_usage_by_plugin ON plugin_usage (plugin, at);

-- What each write added to a run's tokens and cost, and when: the run's
-- turns, its compactions and what its plugins charged. A day's use is a
-- sum over it (an agent's daily cap, ADR 0037).
CREATE TABLE IF NOT EXISTS spend (
  run_id   TEXT NOT NULL REFERENCES runs (id),
  at       TEXT NOT NULL,
  tokens   INTEGER NOT NULL,
  cost_usd REAL NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS spend_by_run ON spend (run_id, at);
