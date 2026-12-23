-- The terminal history of each project's terminals (core-ipc 5.1, 24.2).
ALTER TABLE projects ADD COLUMN terminal_history_lines INTEGER NOT NULL DEFAULT 1000
  CHECK (terminal_history_lines BETWEEN 0 AND 10000);
