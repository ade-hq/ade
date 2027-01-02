CREATE TABLE account_spending (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id),
  revision INTEGER NOT NULL CHECK (revision > 0),
  enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
  restored INTEGER NOT NULL DEFAULT 0 CHECK (restored IN (0, 1)),
  replaced INTEGER NOT NULL DEFAULT 0 CHECK (replaced IN (0, 1)),
  key_slot TEXT,
  limit_minor INTEGER CHECK (limit_minor > 0),
  period TEXT CHECK (period IN ('day', 'week', 'month')),
  task_limit_minor INTEGER CHECK (task_limit_minor > 0),
  consent_actor TEXT,
  consent_at INTEGER,
  consent_revision INTEGER CHECK (consent_revision BETWEEN 1 AND revision),
  CHECK ((consent_actor IS NULL) = (consent_at IS NULL)),
  CHECK ((consent_at IS NULL) = (consent_revision IS NULL)),
  CHECK ((limit_minor IS NULL) = (period IS NULL)),
  CHECK (restored = 1 OR limit_minor IS NOT NULL),
  CHECK (enabled = 0 OR (restored = 0 AND replaced = 0 AND consent_revision IS NOT NULL))
) STRICT;

-- Terminal and task retention must never free money under an account limit.
CREATE TABLE spending_holds (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  line_id TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  key_slot TEXT,
  project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  model TEXT NOT NULL,
  amount_minor INTEGER NOT NULL CHECK (amount_minor >= 0),
  created_at INTEGER NOT NULL,
  unresolved_at INTEGER,
  unfinished_id TEXT,
  unfinished_tokens TEXT CHECK (json_valid(unfinished_tokens)),
  released_by TEXT,
  released_at INTEGER,
  -- A measured under-reservation invalidates the bound for that provider model.
  price_bound_failed INTEGER NOT NULL DEFAULT 0 CHECK (price_bound_failed IN (0, 1)),
  CHECK ((unfinished_id IS NULL) = (unfinished_tokens IS NULL)),
  CHECK ((released_by IS NULL) = (released_at IS NULL)),
  CHECK (released_at IS NULL OR unresolved_at IS NOT NULL),
  PRIMARY KEY (terminal_id, generation, line_id)
) STRICT;

CREATE INDEX spending_holds_by_account ON spending_holds (account_id, created_at);

CREATE TABLE spending_charges (
  client TEXT NOT NULL,
  session_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  amount_minor INTEGER NOT NULL CHECK (amount_minor >= 0),
  charged_at INTEGER NOT NULL,
  PRIMARY KEY (client, session_id, record_id),
  FOREIGN KEY (client, session_id, record_id)
    REFERENCES usage_records (client, session_id, record_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX spending_charges_by_account ON spending_charges (account_id, charged_at);
