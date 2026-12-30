-- A completed automatic gate stop can receive one decision after a restart.
CREATE TABLE gate_continuations (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('pending','claimed','settled')),
  PRIMARY KEY (terminal_id, generation),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;
