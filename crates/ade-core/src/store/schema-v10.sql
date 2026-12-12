ALTER TABLE projects ADD COLUMN task_policy TEXT;   -- JSON TaskPolicy; null until first read (tasks.md 5.6)
ALTER TABLE projects ADD COLUMN task_next INTEGER NOT NULL DEFAULT 1;
CREATE TABLE task_reports (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  text TEXT                                         -- null once deleted (tasks.md 6.3)
) STRICT;
CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  key TEXT NOT NULL,
  title TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('implementation','critical','design','research','routine')),
  body TEXT NOT NULL DEFAULT '',
  words TEXT NOT NULL DEFAULT '[]',                 -- JSON TaskWords[]
  parent_id TEXT REFERENCES tasks(id),
  stacked_on TEXT REFERENCES tasks(id),
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  branch TEXT,                                      -- as last read; kept when the worktree goes
  head TEXT,
  report_id TEXT REFERENCES task_reports(id),       -- what it offers when head is null (tasks.md 1.3)
  max_review_rounds INTEGER,                        -- null: the policy's
  state TEXT NOT NULL CHECK (state IN ('open','closed')),
  last_step TEXT NOT NULL,
  close TEXT,                                       -- JSON TaskClose of the last close
  earlier_closes TEXT NOT NULL DEFAULT '[]',
  created_by TEXT NOT NULL,                         -- JSON TaskActor
  created_at INTEGER NOT NULL,
  opened_at INTEGER NOT NULL,                       -- creation or the last reopening: review rounds count from here
  updated_at INTEGER NOT NULL,
  closed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX tasks_key ON tasks(project_id, key);
CREATE INDEX tasks_open ON tasks(project_id, id) WHERE state = 'open';
CREATE INDEX tasks_closed ON tasks(closed_at) WHERE closed_at IS NOT NULL;
CREATE TABLE review_same_maker (                    -- tasks.md 5.2
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  data TEXT NOT NULL,                               -- JSON TaskSameMaker
  at INTEGER NOT NULL
) STRICT;
CREATE TABLE task_assignments (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES task_assignments(id) ON DELETE CASCADE,
  role_id TEXT REFERENCES roles(id),                -- exactly one of role_id and session (tasks.md 2.1)
  session TEXT,
  purpose TEXT NOT NULL CHECK (purpose IN ('plan','lead','work','review')),
  attempt INTEGER NOT NULL,
  by_actor TEXT NOT NULL,                           -- JSON TaskActor
  note TEXT,
  subject TEXT,                                     -- JSON TaskSubject a review is asked for
  continues_id TEXT REFERENCES task_assignments(id) ON DELETE SET NULL,
  cause TEXT CHECK (cause IN ('limit','exited','replaced')),
  same_maker_id TEXT REFERENCES review_same_maker(id),
  worker_ended TEXT,                                -- JSON TaskWorkerEnded while it stands
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  end TEXT,                                         -- JSON TaskAssignmentEnd without the report's text
  CHECK ((role_id IS NULL) <> (session IS NULL)),
  CHECK (session IS NULL OR purpose IN ('plan','lead'))
) STRICT;
CREATE INDEX task_assignments_task ON task_assignments(task_id, started_at);
CREATE UNIQUE INDEX task_assignments_top ON task_assignments(task_id) WHERE ended_at IS NULL AND parent_id IS NULL;
CREATE UNIQUE INDEX task_assignments_next ON task_assignments(parent_id) WHERE ended_at IS NULL AND parent_id IS NOT NULL;
CREATE INDEX task_assignments_role ON task_assignments(role_id, task_id);   -- every task a role ever worked on (control.md 8)
CREATE UNIQUE INDEX task_assignments_busy ON task_assignments(role_id) WHERE ended_at IS NULL AND purpose IN ('work','review');
CREATE TABLE assignment_generations (
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  client TEXT NOT NULL,
  model TEXT,
  vendors TEXT NOT NULL,                            -- JSON TaskVendor[]
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  PRIMARY KEY (assignment_id, terminal_id, generation)
) STRICT;
CREATE TABLE task_usage (                           -- tasks.md 8.1
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  model TEXT NOT NULL DEFAULT '',
  input_tokens INTEGER NOT NULL,
  cache_read_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  PRIMARY KEY (assignment_id, terminal_id, generation, model)
) STRICT;
CREATE TABLE task_events (
  n INTEGER PRIMARY KEY AUTOINCREMENT,              -- AUTOINCREMENT: a number is never used again
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  by_actor TEXT NOT NULL,
  at INTEGER NOT NULL,
  data TEXT NOT NULL DEFAULT '{}'
) STRICT;
CREATE INDEX task_events_task ON task_events(task_id, n);
CREATE TABLE messages (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
  origin_installation_id TEXT NOT NULL,
  from_actor TEXT NOT NULL,                         -- JSON TaskActor
  from_role_id TEXT REFERENCES roles(id),           -- null: a session, the owner or the core
  to_role_id TEXT REFERENCES roles(id),
  to_session TEXT,                                  -- both null: the owner
  kind TEXT NOT NULL CHECK (kind IN ('note','question','answer','notice')),
  notice TEXT,                                      -- JSON TaskNotice of a notice
  text TEXT NOT NULL,
  reply_to TEXT REFERENCES messages(id) ON DELETE SET NULL,
  answered_at INTEGER,                              -- on a question
  sent_at INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','delivered','acked','failed')),
  deliveries INTEGER NOT NULL DEFAULT 0,
  delivered_at INTEGER,
  delivered_terminal_id TEXT,                       -- with delivered_generation: who has it now
  delivered_generation INTEGER,
  acked_at INTEGER,
  nudge TEXT,                                       -- JSON {at, result}
  failed TEXT,
  CHECK (to_role_id IS NULL OR to_session IS NULL)
) STRICT;
CREATE INDEX messages_inbox ON messages(to_role_id, id) WHERE state IN ('queued','delivered');
CREATE INDEX messages_session ON messages(project_id, to_session, id) WHERE to_session IS NOT NULL AND state IN ('queued','delivered');
CREATE INDEX messages_task ON messages(task_id, id);
CREATE INDEX messages_project ON messages(project_id, id);
CREATE INDEX messages_owner ON messages(project_id, id) WHERE to_role_id IS NULL AND to_session IS NULL AND kind = 'question' AND answered_at IS NULL;
CREATE TABLE review_receipts (                      -- independent reviews only
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  round INTEGER NOT NULL,
  subject TEXT NOT NULL,                            -- JSON TaskSubject
  by_actor TEXT NOT NULL,
  vendors TEXT NOT NULL,
  author_vendors TEXT NOT NULL,
  same_maker_id TEXT REFERENCES review_same_maker(id),
  verdict TEXT NOT NULL CHECK (verdict IN ('approve','changes')),
  files TEXT,
  report_id TEXT NOT NULL REFERENCES task_reports(id),
  at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX review_receipts_round ON review_receipts(task_id, round);
CREATE TABLE fix_verifications (                    -- the lead's checks (tasks.md 5.2)
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  review_id TEXT NOT NULL REFERENCES review_receipts(id) ON DELETE CASCADE,
  data TEXT NOT NULL,                               -- JSON TaskFixVerification
  report_id TEXT NOT NULL REFERENCES task_reports(id),
  at INTEGER NOT NULL
) STRICT;
CREATE INDEX fix_verifications_review ON fix_verifications(review_id, at);
CREATE TABLE review_findings (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  id TEXT NOT NULL,                                 -- F1.2; kept when the severity changes
  action TEXT,                                      -- JSON {action, ref, by, at}; null while open
  PRIMARY KEY (task_id, id)
) STRICT;
CREATE TABLE finding_reports (                      -- what each review said about it
  task_id TEXT NOT NULL,
  finding_id TEXT NOT NULL,
  receipt_id TEXT NOT NULL REFERENCES review_receipts(id) ON DELETE CASCADE,
  severity TEXT NOT NULL CHECK (severity IN ('blocking','minor')),
  observed INTEGER NOT NULL CHECK (observed IN (0,1)),
  place TEXT,
  text TEXT NOT NULL,
  PRIMARY KEY (task_id, finding_id, receipt_id),
  FOREIGN KEY (task_id, finding_id) REFERENCES review_findings(task_id, id) ON DELETE CASCADE
) STRICT;
CREATE TABLE ci_receipts (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  head TEXT NOT NULL,
  check_name TEXT NOT NULL,
  check_id INTEGER NOT NULL,
  run_id INTEGER,                                   -- null: the answer named none
  attempt INTEGER,
  data TEXT NOT NULL,                               -- JSON TaskCiReceipt
  accepted INTEGER NOT NULL CHECK (accepted IN (0,1)),
  final INTEGER NOT NULL CHECK (final IN (0,1)),
  superseded_by TEXT REFERENCES ci_receipts(id) ON DELETE SET NULL,
  read_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX ci_receipts_check ON ci_receipts(project_id, check_id);
CREATE INDEX ci_receipts_head ON ci_receipts(project_id, head, check_name, check_id);
CREATE TABLE merge_receipts (                       -- one update of the target
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  state TEXT NOT NULL CHECK (state IN ('approved','merged','void')),
  data TEXT NOT NULL,                               -- JSON TaskMergeReceipt without members
  at INTEGER NOT NULL
) STRICT;
CREATE TABLE merge_members (
  receipt_id TEXT NOT NULL REFERENCES merge_receipts(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('approved','merged','void')),   -- the receipt's
  data TEXT NOT NULL,                               -- JSON TaskMergeMember
  PRIMARY KEY (receipt_id, position)
) STRICT;
CREATE INDEX merge_members_task ON merge_members(task_id);
CREATE UNIQUE INDEX merge_members_approved ON merge_members(task_id) WHERE state = 'approved';
