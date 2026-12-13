CREATE TABLE account_moves_v13 (
  move_id TEXT PRIMARY KEY,
  op_id TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  role_key TEXT NOT NULL,               -- role id, or the terminal id for a tab without a role
  generation INTEGER NOT NULL,          -- the tab's generation at admission
  client TEXT NOT NULL,
  from_account_id TEXT NOT NULL REFERENCES accounts(id),
  to_account_id TEXT NOT NULL REFERENCES accounts(id),
  trigger TEXT NOT NULL CHECK (trigger IN ('manual','limit_prompt','relaunch')),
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
INSERT INTO account_moves_v13 (
  move_id, op_id, terminal_id, role_key, generation, client, from_account_id, to_account_id,
  trigger, evidence, vendor_session_id, state, outcome, lost, carried, failure,
  created_at, updated_at, finished_at
)
SELECT
  move_id, op_id, terminal_id, role_key, generation, client, from_account_id, to_account_id,
  trigger, evidence, vendor_session_id, state, outcome, lost, carried, failure,
  created_at, updated_at, finished_at
FROM account_moves;
DROP TABLE account_moves;
ALTER TABLE account_moves_v13 RENAME TO account_moves;
CREATE UNIQUE INDEX account_moves_one_per_role ON account_moves(role_key) WHERE finished_at IS NULL;
