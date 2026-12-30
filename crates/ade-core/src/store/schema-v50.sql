-- Orders held before admission while the person reviews ADE's Codex hooks.
CREATE TABLE codex_task_starts (
  op_id TEXT PRIMARY KEY NOT NULL,
  project_id TEXT NOT NULL REFERENCES projects(id),
  role_id TEXT NOT NULL UNIQUE REFERENCES roles(id),
  task_id TEXT NOT NULL REFERENCES tasks(id),
  account_id TEXT REFERENCES accounts(id),
  home TEXT NOT NULL,
  cwd TEXT NOT NULL,
  program TEXT NOT NULL,
  scoped INTEGER NOT NULL CHECK (scoped IN (0, 1)),
  hook_revision TEXT NOT NULL,
  uses_plan INTEGER NOT NULL CHECK (uses_plan IN (0, 1)),
  person_stop_release TEXT,
  args TEXT NOT NULL CHECK (json_type(args, '$.prompt') IS NULL),
  args_hash BLOB NOT NULL CHECK (length(args_hash) = 32),
  principal TEXT NOT NULL,
  scope TEXT NOT NULL,
  terms BLOB CHECK (terms IS NULL OR length(terms) = 32),
  blocker TEXT,
  staged_role INTEGER NOT NULL CHECK (staged_role IN (0, 1)),
  prompt_source TEXT NOT NULL CHECK (prompt_source IN ('none', 'first_prompt', 'memory')),
  state TEXT NOT NULL CHECK (state IN ('checking', 'waiting', 'declined', 'proceed', 'reorder')),
  setup_terminal_id TEXT REFERENCES terminals(id) ON DELETE SET NULL,
  notified INTEGER NOT NULL CHECK (notified IN (0, 1)),
  proof_notified INTEGER NOT NULL CHECK (proof_notified IN (0, 1)),
  created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX codex_task_starts_home ON codex_task_starts(home, hook_revision);
CREATE INDEX codex_task_starts_project ON codex_task_starts(project_id);

CREATE TRIGGER codex_task_starts_remove_project AFTER UPDATE OF removed_at ON projects
WHEN NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM codex_task_starts WHERE project_id = NEW.id;
END;

CREATE TRIGGER codex_task_starts_remove_role AFTER UPDATE OF removed_at ON roles
WHEN NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM codex_task_starts WHERE role_id = NEW.id;
END;
