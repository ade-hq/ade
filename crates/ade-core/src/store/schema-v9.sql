ALTER TABLE roles ADD COLUMN seat TEXT CHECK (seat IN ('pm','lead','duty','worker','reviewer','agent'));
ALTER TABLE roles ADD COLUMN started_by TEXT NOT NULL DEFAULT '{"kind":"owner"}';
ALTER TABLE roles ADD COLUMN keep TEXT;
UPDATE roles SET seat = CASE WHEN key IN ('pm','lead','agent') THEN key ELSE 'worker' END;

CREATE TABLE control_sessions (
  name TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  seat TEXT NOT NULL CHECK (seat IN ('pm','lead','duty')),
  proof_sha256 BLOB NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE control_overage (
  project_id TEXT NOT NULL REFERENCES projects(id),
  account_id TEXT NOT NULL REFERENCES accounts(id),
  overage TEXT NOT NULL CHECK (overage IN ('possible','unknown')),
  consented_at INTEGER NOT NULL,
  PRIMARY KEY (project_id, account_id)
) STRICT;

CREATE TRIGGER control_project_removed AFTER UPDATE OF removed_at ON projects
WHEN NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM control_sessions WHERE project_id = NEW.id;
  DELETE FROM control_overage WHERE project_id = NEW.id;
END;

CREATE TRIGGER control_account_changed AFTER UPDATE OF kind, removed_at ON accounts
WHEN NEW.kind <> OLD.kind OR NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM control_overage WHERE account_id = NEW.id;
END;
