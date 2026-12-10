CREATE TABLE claude_usage_probe_blocks (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  cli_version TEXT NOT NULL,
  PRIMARY KEY (account_id, cli_version)
) STRICT;
