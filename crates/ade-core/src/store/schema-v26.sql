CREATE TABLE pick_holds (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  until_ms INTEGER NOT NULL,
  lifted_at INTEGER,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX pick_holds_account ON pick_holds(account_id, seq DESC);

CREATE TABLE pick_hold_revision (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  revision INTEGER NOT NULL
) STRICT;
INSERT INTO pick_hold_revision VALUES (1, 0);

CREATE TABLE pick_exceptions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  start_op_id TEXT NOT NULL,
  data TEXT NOT NULL,
  consumed_by TEXT,
  UNIQUE (project_id, start_op_id)
) STRICT;

-- op_id: the operation, move or handover an admitted choice belongs to, `refused:<operation>` for
-- a refused choice, and null for an outcome of the decision.
CREATE TABLE pick_history (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  decision_id TEXT NOT NULL,
  op_id TEXT UNIQUE,
  project_id TEXT NOT NULL REFERENCES projects(id),
  role_id TEXT,
  task_id TEXT,
  parent_id TEXT,
  at INTEGER NOT NULL,
  settled INTEGER NOT NULL CHECK (settled IN (0, 1)),
  data TEXT NOT NULL,
  UNIQUE (decision_id, data)
) STRICT;
CREATE INDEX pick_history_project ON pick_history(project_id, seq);
CREATE INDEX pick_history_decision ON pick_history(decision_id, seq);
CREATE UNIQUE INDEX pick_history_root ON pick_history(decision_id) WHERE op_id IS NOT NULL;
