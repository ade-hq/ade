CREATE TABLE codex_reset_attempts (
  operation_id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  usage_account_id TEXT NOT NULL CHECK (length(usage_account_id) > 0),
  credit_id TEXT NOT NULL CHECK (length(credit_id) > 0),
  expires_at INTEGER,
  idempotency_key TEXT NOT NULL UNIQUE,
  outcome TEXT CHECK (outcome IN (
    'reset', 'nothing_to_reset', 'no_credit', 'already_redeemed', 'not_sent', 'expired'
  ))
) STRICT;

CREATE UNIQUE INDEX codex_reset_attempts_pending
  ON codex_reset_attempts(usage_account_id) WHERE outcome IS NULL;

CREATE UNIQUE INDEX codex_reset_attempts_used_grant
  ON codex_reset_attempts(usage_account_id, credit_id)
  WHERE outcome IS NULL OR outcome IN ('reset', 'already_redeemed');
