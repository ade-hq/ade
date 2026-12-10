CREATE TABLE accounts (
  id TEXT PRIMARY KEY,
  client TEXT NOT NULL CHECK (client IN ('claude_code','codex','qwen_code','antigravity')),
  label TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('subscription','api_key','prepaid')),
  overage TEXT NOT NULL DEFAULT 'unknown' CHECK (overage IN ('none','possible','unknown')),
  home_path TEXT NOT NULL,              -- display path
  home_canonical TEXT NOT NULL,
  home_file_id TEXT NOT NULL,           -- Paths::file_id, text form
  home_location TEXT NOT NULL CHECK (home_location IN ('client_default','ade','elsewhere')),
  home_origin TEXT NOT NULL CHECK (home_origin IN ('adopted','created')),
  is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0,1)),
  projection TEXT NOT NULL CHECK (projection IN ('ade','external','none')),
  sole_writer_confirmed_at INTEGER,     -- when the owner confirmed no other writer (2.5); NULL for created homes
  sign_in TEXT NOT NULL,                -- JSON AccountSignIn; holds no secret
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER                    -- soft delete; the folder is never touched
) STRICT;
CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical) WHERE removed_at IS NULL;
CREATE UNIQUE INDEX accounts_one_default ON accounts(client) WHERE is_default = 1 AND removed_at IS NULL;
CREATE TABLE account_readings (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id),
  reading TEXT NOT NULL,                -- JSON AccountLimitReading, the latest only
  read_at INTEGER NOT NULL
) STRICT;
CREATE TABLE project_account_settings (
  project_id TEXT PRIMARY KEY REFERENCES projects(id),
  auto_move INTEGER NOT NULL DEFAULT 0 CHECK (auto_move IN (0,1))   -- stays 0 until S4 (3.4)
) STRICT;
CREATE TABLE project_accounts (
  project_id TEXT NOT NULL REFERENCES projects(id),
  account_id TEXT NOT NULL REFERENCES accounts(id),
  position INTEGER NOT NULL,
  spend_cap TEXT,                       -- JSON AccountSpendCap or NULL
  PRIMARY KEY (project_id, account_id)
) STRICT;
CREATE TABLE terminal_accounts (        -- a tab's bindings (3.3) for its current generation
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  resolved_by TEXT NOT NULL CHECK (resolved_by IN ('explicit','role','project','client_default')),
  PRIMARY KEY (terminal_id, client)
) STRICT;
CREATE TABLE role_accounts (            -- S2 adds the foreign key to its roles table
  role_id TEXT NOT NULL,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  PRIMARY KEY (role_id, client)
) STRICT;
CREATE TABLE account_moves (
  move_id TEXT PRIMARY KEY,
  op_id TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,               -- role id, or the terminal id for a tab without a role
  generation INTEGER NOT NULL,          -- the tab's generation at admission
  client TEXT NOT NULL,
  from_account_id TEXT NOT NULL REFERENCES accounts(id),
  to_account_id TEXT NOT NULL REFERENCES accounts(id),
  trigger TEXT NOT NULL CHECK (trigger IN ('manual','limit_prompt')),
  evidence TEXT,                        -- JSON AccountMoveEvidence
  vendor_session_id TEXT NOT NULL,
  state TEXT NOT NULL,
  outcome TEXT CHECK (outcome IN ('moved','rolled_back','old_lost')),
  lost TEXT NOT NULL DEFAULT '[]',      -- JSON list: pending_continuation, prompt_input (5.4)
  carried TEXT,                         -- JSON: path, byte length and SHA-256 of each file copied (5.5), checked in verifying
  failure TEXT,                         -- JSON Error
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  finished_at INTEGER
) STRICT;
CREATE UNIQUE INDEX account_moves_one_per_role ON account_moves(role_key) WHERE finished_at IS NULL;
CREATE TABLE account_departures (       -- never back before the window resets (5.3)
  role_key TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  until INTEGER,                        -- NULL: until a later reading shows room
  PRIMARY KEY (role_key, account_id)
) STRICT;
CREATE TABLE account_move_blocks (      -- an automatic move with no target (5.3); no target account
  block_id TEXT PRIMARY KEY,
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,
  client TEXT NOT NULL,
  from_account_id TEXT NOT NULL REFERENCES accounts(id),
  evidence TEXT NOT NULL,               -- JSON AccountMoveEvidence
  skipped TEXT NOT NULL,                -- JSON list of AccountMoveSkip
  created_at INTEGER NOT NULL,
  cleared_at INTEGER                    -- the session ended or a later move of the role succeeded
) STRICT;
PRAGMA user_version = 3;
