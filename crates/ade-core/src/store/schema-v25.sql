ALTER TABLE project_account_settings
  ADD COLUMN plan_mode TEXT NOT NULL DEFAULT 'legacy' CHECK (plan_mode IN ('legacy', 'managed'));
ALTER TABLE project_account_settings
  ADD COLUMN revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0);
ALTER TABLE project_account_settings
  ADD COLUMN legacy_policy TEXT;

ALTER TABLE project_accounts
  ADD COLUMN limit_share_percent INTEGER CHECK (limit_share_percent BETWEEN 0 AND 100);
ALTER TABLE project_accounts
  ADD COLUMN five_hour_share_percent INTEGER CHECK (five_hour_share_percent BETWEEN 0 AND 100);

CREATE TABLE project_account_overflow (
  project_id TEXT NOT NULL REFERENCES projects(id),
  account_id TEXT NOT NULL REFERENCES accounts(id),
  position INTEGER NOT NULL,
  max_percent INTEGER CHECK (max_percent BETWEEN 0 AND 100),
  window TEXT,
  CHECK ((max_percent IS NULL AND window IS NULL) OR
         (max_percent IS NOT NULL AND window IS NOT NULL AND length(window) > 0)),
  PRIMARY KEY (project_id, account_id)
) STRICT;

CREATE TABLE account_plan_default (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  revision INTEGER NOT NULL CHECK (revision >= 0),
  plan TEXT
) STRICT;
INSERT INTO account_plan_default (singleton, revision) VALUES (1, 0);
PRAGMA user_version = 25;
