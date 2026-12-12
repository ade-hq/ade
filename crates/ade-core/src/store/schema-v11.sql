CREATE TABLE window_close (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  behavior TEXT NOT NULL CHECK (behavior IN ('keep', 'stop', 'ask')),
  restore_list TEXT,
  restore_summary TEXT,
  summary_dismissed INTEGER NOT NULL DEFAULT 0 CHECK (summary_dismissed IN (0, 1))
) STRICT;
INSERT INTO window_close (singleton, behavior) VALUES (1, 'keep');

CREATE TABLE window_restore_limits (
  terminal_id TEXT PRIMARY KEY REFERENCES terminals(id) ON DELETE CASCADE,
  generation INTEGER NOT NULL,
  resets_at TEXT
) STRICT;
