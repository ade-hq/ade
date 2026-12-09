CREATE TABLE installation (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  id TEXT NOT NULL
) STRICT;

ALTER TABLE projects ADD COLUMN origin TEXT NOT NULL DEFAULT '{"kind":"local"}';
