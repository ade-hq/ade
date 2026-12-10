CREATE TABLE roles (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  key TEXT NOT NULL,                  -- slug rule of 4.1
  title TEXT NOT NULL,
  client TEXT NOT NULL CHECK (client IN ('claude_code','codex','qwen_code','antigravity')),
  model TEXT,                         -- saved accounts per client: role_accounts (accounts.md 3.4)
  effort TEXT,
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,  -- null: the main worktree
  session TEXT,                       -- JSON AdapterSession, the bound vendor session
  history TEXT NOT NULL DEFAULT '[]', -- JSON array of AdapterSession, newest first, at most 20
  state TEXT NOT NULL,                -- AdapterState or 'never_started'
  state_since INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX roles_live_key ON roles(project_id, key) WHERE removed_at IS NULL;
ALTER TABLE terminals ADD COLUMN role_id TEXT REFERENCES roles(id);
CREATE UNIQUE INDEX terminals_role ON terminals(role_id) WHERE role_id IS NOT NULL;  -- adapters.md I1
ALTER TABLE generations ADD COLUMN launch TEXT;  -- JSON: client, account_id, program, args with the prompt as <prompt>,
                                                 -- env names, model, effort, session mode and id (adapters.md 2.1 step 5)
ALTER TABLE projects ADD COLUMN agent_mode TEXT NOT NULL DEFAULT 'single' CHECK (agent_mode IN ('single','team'));
CREATE TABLE usage_buckets (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  session_id TEXT NOT NULL DEFAULT '',  -- '' before the session is bound
  model TEXT NOT NULL DEFAULT '',
  hour INTEGER NOT NULL,                -- start of the UTC hour, ms
  project_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  client TEXT NOT NULL,
  account_id TEXT,
  input_tokens INTEGER NOT NULL,
  cache_read_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  reasoning_tokens INTEGER,
  cost_usd_estimate REAL,
  source TEXT NOT NULL CHECK (source IN ('transcript','session_file','statusline','hook')),
  PRIMARY KEY (terminal_id, generation, session_id, model, hour)
) STRICT;
CREATE INDEX usage_buckets_project_hour ON usage_buckets(project_id, hour);
-- role_accounts (accounts.md 7) gains its foreign key: SQLite cannot add one to an existing table,
-- so the step rebuilds it by https://sqlite.org/lang_altertable.html#otheralter. It copies nothing:
-- before this step no role exists, so the table must be empty (below).
DROP TABLE role_accounts;
CREATE TABLE role_accounts (
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE RESTRICT,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  PRIMARY KEY (role_id, client)
) STRICT;
CREATE TABLE usage_records (            -- adapters.md 7 rule 4: each vendor record counted once
  client TEXT NOT NULL,
  session_id TEXT NOT NULL,
  record_id TEXT NOT NULL,              -- Claude message.id, Codex TokenUsageRecord.response_id
  counted_at INTEGER NOT NULL,
  PRIMARY KEY (client, session_id, record_id)
) STRICT;
CREATE TABLE adapter_cursors (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  path TEXT NOT NULL,                   -- the session file read (adapters.md 5.1)
  boundary INTEGER NOT NULL,            -- the file's length before the spawn (adapters.md 7 rule 3)
  read_bytes INTEGER NOT NULL,          -- bytes read so far, starting at boundary
  PRIMARY KEY (terminal_id, generation, path),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;
