CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  key TEXT NOT NULL,                  -- folder key, rule of 4.1
  name TEXT NOT NULL,                 -- display name
  path TEXT NOT NULL,                 -- display path
  canonical_path TEXT NOT NULL,
  file_id TEXT NOT NULL,              -- Paths::file_id in its text form (platform.md 4.1)
  common_dir TEXT NOT NULL,           -- canonical; repository identity (4.3)
  common_dir_file_id TEXT NOT NULL,
  default_branch TEXT,
  state TEXT NOT NULL CHECK (state IN ('ok','missing','not_a_repository','identity_changed')),
  added_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER                  -- soft delete: removed from the list, files untouched
) STRICT;
CREATE UNIQUE INDEX projects_live_key ON projects(key) WHERE removed_at IS NULL;
CREATE UNIQUE INDEX projects_identity ON projects(common_dir) WHERE removed_at IS NULL;
CREATE INDEX projects_common_dir_file_id ON projects(common_dir_file_id);
CREATE TABLE operations (
  op_id TEXT PRIMARY KEY,             -- UUIDv7 chosen by the client
  op TEXT NOT NULL,
  args_hash TEXT NOT NULL,            -- SHA-256 of the canonical arguments (2.8)
  target_kind TEXT,
  target_id TEXT,
  scope TEXT NOT NULL,                -- JSON: the target's project, task, terminal, generation at admission (2.8)
  principal TEXT NOT NULL,            -- JSON Principal; owner via peer in S1
  state TEXT NOT NULL CHECK (state IN ('running','succeeded','failed')),
  phase TEXT,
  plan TEXT,                          -- JSON: recorded phases and evidence
  trees TEXT,                         -- JSON array of RecordedTree of its Git steps (4.4.8)
  unit_kind TEXT CHECK (unit_kind IN ('cgroup','job','session','unknown')),  -- of the instance that launched its Git step (4.5.10)
  survivors TEXT NOT NULL DEFAULT 'none' CHECK (survivors IN ('none','possible')),
  result TEXT,                        -- JSON result, exactly as first sent
  error TEXT,                         -- JSON Error
  core_instance TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  finished_at INTEGER
) STRICT;
CREATE INDEX operations_running ON operations(state) WHERE state = 'running';
CREATE INDEX operations_finished ON operations(finished_at) WHERE finished_at IS NOT NULL;
CREATE INDEX operations_survivors ON operations(survivors) WHERE survivors <> 'none';
CREATE TABLE worktrees (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  path TEXT NOT NULL,                 -- display path, as Git reports it
  canonical_path TEXT,                -- null exactly when path_issue is set
  file_id TEXT,
  admin_dir TEXT,                     -- Git's administrative directory of a linked worktree
  location TEXT NOT NULL CHECK (location IN ('main','sibling','external')),
  origin TEXT NOT NULL CHECK (origin IN ('ade','discovered')),
  task TEXT,
  branch TEXT,
  head TEXT,
  base_commit TEXT,
  state TEXT NOT NULL CHECK (state IN ('creating','ready','missing','removing','failed')),
  prior_state TEXT,                   -- the state before 'removing'
  locked INTEGER NOT NULL DEFAULT 0 CHECK (locked IN (0,1)),
  locked_reason TEXT,
  prunable_reason TEXT,
  path_issue TEXT CHECK (path_issue IN ('non_utf8','unc','too_long')),
  failure TEXT,                       -- JSON Error when state = 'failed'
  created_op TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  seen_at INTEGER                     -- last time Git listed it
) STRICT;
CREATE INDEX worktrees_project ON worktrees(project_id);
CREATE UNIQUE INDEX worktrees_canonical ON worktrees(project_id, canonical_path) WHERE canonical_path IS NOT NULL;
CREATE TABLE terminals (
  id TEXT PRIMARY KEY,
  project_id TEXT REFERENCES projects(id),
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  cwd TEXT NOT NULL,
  cwd_canonical TEXT NOT NULL,
  shell_program TEXT NOT NULL,
  shell_args TEXT NOT NULL,           -- JSON array
  env_names TEXT NOT NULL,            -- JSON array of names; values are never stored
  title_user TEXT,
  cols INTEGER NOT NULL CHECK (cols BETWEEN 2 AND 500),
  rows INTEGER NOT NULL CHECK (rows BETWEEN 1 AND 500),
  state TEXT NOT NULL CHECK (state IN ('starting','running','exited','lost','closed')),
  generation INTEGER NOT NULL,
  position INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  closed_at INTEGER
) STRICT;
CREATE INDEX terminals_project ON terminals(project_id);
CREATE INDEX terminals_worktree ON terminals(worktree_id);
CREATE TABLE generations (
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  n INTEGER NOT NULL,
  op_id TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  state TEXT NOT NULL CHECK (state IN ('spawning','running','ended')),
  boot TEXT NOT NULL,                 -- boot identity when it started (1.6, A18)
  process TEXT,                       -- JSON ProcessIdentity
  tree TEXT,                          -- JSON RecordedTree (platform.md 1.5.2), last record() taken
  unit_kind TEXT NOT NULL CHECK (unit_kind IN ('cgroup','job','session','unknown')),  -- of the launching instance (4.5.10)
  cwd_canonical TEXT NOT NULL,
  core_instance TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  end_reason TEXT CHECK (end_reason IN ('exited','closed','core_stop','core_crash','reboot','spawn_failed')),
  exit_status TEXT,                   -- JSON ExitStatus, serde form (4.1)
  forced INTEGER CHECK (forced IN (0,1)),
  final_seq INTEGER,
  survivors TEXT NOT NULL DEFAULT 'none' CHECK (survivors IN ('none','possible')),
  PRIMARY KEY (terminal_id, n)
) STRICT;
CREATE INDEX generations_open ON generations(terminal_id) WHERE ended_at IS NULL;
CREATE INDEX generations_survivors ON generations(survivors) WHERE survivors <> 'none';

CREATE TABLE backups (
  path TEXT PRIMARY KEY,              -- final name in backups/ (6.4)
  from_version INTEGER NOT NULL,
  to_version INTEGER NOT NULL,
  created_at INTEGER NOT NULL
) STRICT;
