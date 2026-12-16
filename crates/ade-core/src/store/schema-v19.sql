CREATE TABLE task_return_stops (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  owner_input INTEGER NOT NULL,
  observation INTEGER NOT NULL,
  PRIMARY KEY (terminal_id, generation),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;

CREATE TABLE task_dispatch_queue (
  op_id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  dispatcher TEXT NOT NULL,
  principal TEXT NOT NULL,
  target_role_id TEXT NOT NULL REFERENCES roles(id),
  target_generation INTEGER NOT NULL,
  purpose TEXT NOT NULL CHECK (purpose IN ('work','review')),
  attempt INTEGER NOT NULL CHECK (attempt >= 1),
  args TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  superseded_at INTEGER,
  state TEXT NOT NULL CHECK (state IN ('queued','admitted','refused','withdrawn','superseded')),
  reason TEXT CHECK (reason IN ('author_running','approval_pending')),
  assignment_id TEXT REFERENCES task_assignments(id),
  approval_revision TEXT NOT NULL,
  launch_op_id TEXT,
  error TEXT
) STRICT;

CREATE UNIQUE INDEX task_dispatch_queue_active ON task_dispatch_queue(task_id) WHERE state = 'queued';
