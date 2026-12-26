CREATE TABLE task_dispatch_queue_v39 (
  op_id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  dispatcher TEXT NOT NULL,
  principal TEXT NOT NULL,
  target_role_id TEXT NOT NULL REFERENCES roles(id),
  target_generation INTEGER NOT NULL,
  purpose TEXT NOT NULL CHECK (purpose IN ('lead','work','review')),
  attempt INTEGER NOT NULL CHECK (attempt >= 1),
  args TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  superseded_at INTEGER,
  state TEXT NOT NULL CHECK (state IN ('queued','admitted','refused','withdrawn','superseded')),
  reason TEXT CHECK (reason IN ('author_running','approval_pending')),
  assignment_id TEXT REFERENCES task_assignments(id),
  approval_revision TEXT NOT NULL,
  launch_op_id TEXT,
  error TEXT,
  idle_input INTEGER
) STRICT;

INSERT INTO task_dispatch_queue_v39 (
  op_id, task_id, dispatcher, principal, target_role_id, target_generation, purpose, attempt,
  args, created_at, superseded_at, state, reason, assignment_id, approval_revision, launch_op_id,
  error
)
SELECT op_id, task_id, dispatcher, principal, target_role_id, target_generation, purpose, attempt,
  args, created_at, superseded_at, state, reason, assignment_id, approval_revision, launch_op_id,
  error
FROM task_dispatch_queue;

DROP TABLE task_dispatch_queue;
ALTER TABLE task_dispatch_queue_v39 RENAME TO task_dispatch_queue;
CREATE UNIQUE INDEX task_dispatch_queue_active ON task_dispatch_queue(task_id) WHERE state = 'queued';

ALTER TABLE roles ADD COLUMN legacy_title TEXT;
