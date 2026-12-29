-- ADE-1138 storage proposal. Migration step UNASSIGNED until the integration join.
-- The migration installer owns the transaction, foreign-key checks and user_version.
-- Apply on both fresh install and upgrade at the next free step of the joined schema.
-- Existing projects, roles and accounts supply the referenced IDs. There is no backfill.

CREATE TABLE role_start_refusals (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,
  role_id TEXT REFERENCES roles(id) ON DELETE CASCADE,
  anchor_role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  generation INTEGER CHECK (generation > 0),
  refusal_id TEXT NOT NULL UNIQUE,
  asker_role_id TEXT NOT NULL, -- historical display identity
  asker_title TEXT NOT NULL,
  action TEXT NOT NULL CHECK (action IN ('start', 'relaunch', 'lead')),
  reason TEXT NOT NULL CHECK (reason IN ('vendor_limit_reached', 'vendor_limit_unknown')),
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  account_label TEXT NOT NULL,
  reset_anchor_at INTEGER CHECK (reset_anchor_at >= 0),
  resets_at INTEGER CHECK (resets_at >= 0),
  refused_at INTEGER NOT NULL CHECK (refused_at >= 0),
  reading_at INTEGER CHECK (reading_at >= 0),
  relieved_at INTEGER CHECK (relieved_at >= 0),
  dismissed_at INTEGER CHECK (dismissed_at >= 0),
  notified_at INTEGER CHECK (notified_at >= 0),

  new_role_title TEXT,
  start_spec TEXT, -- normalized JSON: client, cwd, model?, effort?, size?, control?
  first_prompt TEXT,
  task_id TEXT,
  task_holder_assignment_id TEXT,
  task_holder_kind TEXT CHECK (task_holder_kind IN ('role', 'cli')),
  task_holder_id TEXT, -- role ID or public CLI task-holder session name
  task_purpose TEXT CHECK (task_purpose IN ('lead', 'work', 'review')),
  task_note TEXT,
  task_continues_assignment_id TEXT,
  task_continues_cause TEXT CHECK (task_continues_cause IN ('limit', 'exited', 'replaced')),

  PRIMARY KEY (project_id, role_key),
  CHECK ((reset_anchor_at IS NULL) = (resets_at IS NULL)),
  CHECK (
    (role_id IS NULL AND action = 'start' AND generation IS NULL
      AND anchor_role_id = asker_role_id AND new_role_title IS NOT NULL
      AND start_spec IS NOT NULL)
    OR
    (role_id IS NOT NULL AND anchor_role_id = role_id AND new_role_title IS NULL
      AND start_spec IS NULL AND first_prompt IS NULL AND task_id IS NULL)
  ),
  CHECK (start_spec IS NULL OR json_type(start_spec) = 'object'),
  CHECK ((task_id IS NULL) = (task_holder_assignment_id IS NULL)),
  CHECK ((task_id IS NULL) = (task_holder_kind IS NULL)),
  CHECK ((task_id IS NULL) = (task_holder_id IS NULL)),
  CHECK ((task_id IS NULL) = (task_purpose IS NULL)),
  CHECK (task_id IS NOT NULL OR (task_note IS NULL AND task_continues_assignment_id IS NULL)),
  CHECK ((task_continues_assignment_id IS NULL) = (task_continues_cause IS NULL))
) STRICT;

CREATE INDEX role_start_refusals_anchor ON role_start_refusals(anchor_role_id);
CREATE INDEX role_start_refusals_account ON role_start_refusals(account_id);

CREATE TRIGGER role_start_refusals_project_removed
AFTER UPDATE OF removed_at ON projects
WHEN OLD.removed_at IS NULL AND NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM role_start_refusals WHERE project_id = NEW.id;
END;

CREATE TRIGGER role_start_refusals_role_removed
AFTER UPDATE OF removed_at ON roles
WHEN OLD.removed_at IS NULL AND NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM role_start_refusals WHERE anchor_role_id = NEW.id;
END;

CREATE TRIGGER role_start_refusals_account_removed
AFTER UPDATE OF removed_at ON accounts
WHEN OLD.removed_at IS NULL AND NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM role_start_refusals WHERE account_id = NEW.id;
END;

-- The generation settles in the same transaction as its terminal and receipt.
-- The prepared generation already has its terminal and role IDs.
CREATE TRIGGER role_start_refusals_generation_started
AFTER UPDATE OF state ON generations
WHEN OLD.state = 'spawning' AND NEW.state = 'running'
BEGIN
  DELETE FROM role_start_refusals
  WHERE (project_id, role_key) IN (
    SELECT roles.project_id, roles.key
    FROM terminals JOIN roles ON roles.id = terminals.role_id
    WHERE terminals.id = NEW.terminal_id
      AND (role_start_refusals.role_id IS NULL OR role_start_refusals.role_id = roles.id)
  )
  AND (generation IS NULL OR generation < NEW.n);
END;
