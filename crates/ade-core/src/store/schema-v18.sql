-- Client identities are validated by the Rust registry.
CREATE TABLE accounts_v18 (
  id TEXT PRIMARY KEY,
  client TEXT NOT NULL,
  label TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('subscription','api_key','prepaid')),
  overage TEXT NOT NULL DEFAULT 'unknown' CHECK (overage IN ('none','possible','unknown')),
  home_path TEXT NOT NULL,
  home_canonical TEXT NOT NULL,
  home_file_id TEXT NOT NULL,
  home_location TEXT NOT NULL CHECK (home_location IN ('client_default','ade','elsewhere')),
  home_origin TEXT NOT NULL CHECK (home_origin IN ('adopted','created')),
  is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0,1)),
  projection TEXT NOT NULL CHECK (projection IN ('ade','external','none')),
  sole_writer_confirmed_at INTEGER,
  sign_in TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER,
  limit_ceiling_percent INTEGER CHECK (limit_ceiling_percent IS NULL OR (limit_ceiling_percent BETWEEN 0 AND 100 AND kind = 'subscription')),
  adapter_version INTEGER NOT NULL DEFAULT 1 CHECK (adapter_version > 0)
) STRICT;
INSERT INTO accounts_v18 (
  id, client, label, kind, overage, home_path,
  home_canonical, home_file_id, home_location, home_origin, is_default, projection,
  sole_writer_confirmed_at, sign_in, created_at, updated_at, removed_at, limit_ceiling_percent,
  adapter_version
)
SELECT
  id, client, label, kind, overage, home_path,
  home_canonical, home_file_id, home_location, home_origin, is_default, projection,
  sole_writer_confirmed_at, sign_in, created_at, updated_at, removed_at, limit_ceiling_percent,
  adapter_version
FROM accounts;
DROP TABLE accounts;
ALTER TABLE accounts_v18 RENAME TO accounts;

CREATE TABLE roles_v18 (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  key TEXT NOT NULL,
  title TEXT NOT NULL,
  client TEXT NOT NULL,
  model TEXT,
  effort TEXT,
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  session TEXT,
  history TEXT NOT NULL DEFAULT '[]',
  state TEXT NOT NULL,
  state_since INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER,
  first_prompt TEXT,
  standing TEXT,
  seat TEXT CHECK (seat IN ('pm','lead','duty','worker','reviewer','agent')),
  started_by TEXT NOT NULL DEFAULT '{"kind":"owner"}',
  keep TEXT
) STRICT;
INSERT INTO roles_v18 (
  id, project_id, key, title, client, model,
  effort, worktree_id, session, history, state, state_since,
  created_at, updated_at, removed_at, first_prompt, standing, seat,
  started_by, keep
)
SELECT
  id, project_id, key, title, client, model,
  effort, worktree_id, session, history, state, state_since,
  created_at, updated_at, removed_at, first_prompt, standing, seat,
  started_by, keep
FROM roles;
DROP TABLE roles;
ALTER TABLE roles_v18 RENAME TO roles;

CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical) WHERE removed_at IS NULL;
CREATE UNIQUE INDEX accounts_one_default ON accounts(client) WHERE is_default = 1 AND removed_at IS NULL;
CREATE UNIQUE INDEX roles_live_key ON roles(project_id, key) WHERE removed_at IS NULL;

CREATE TRIGGER control_account_changed AFTER UPDATE OF kind, removed_at ON accounts
WHEN NEW.kind <> OLD.kind OR NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM control_overage WHERE account_id = NEW.id;
END;
