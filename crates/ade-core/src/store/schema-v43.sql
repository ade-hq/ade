CREATE TABLE project_claude_copy_accounts (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  PRIMARY KEY (project_id, account_id)
) STRICT;

CREATE TRIGGER revoke_claude_copy_on_project_removal
AFTER UPDATE OF removed_at ON projects WHEN NEW.removed_at IS NOT NULL
BEGIN
  DELETE FROM project_claude_copy_accounts WHERE project_id = NEW.id;
END;

CREATE TRIGGER revoke_claude_copy_on_account_change
AFTER UPDATE OF removed_at, profile_retired, home_canonical, home_file_id, sign_in ON accounts
WHEN NEW.removed_at IS NOT NULL OR NEW.profile_retired = 1
  OR NEW.home_canonical != OLD.home_canonical OR NEW.home_file_id != OLD.home_file_id
  OR json_extract(NEW.sign_in, '$.state') = 'signed_out'
  OR (json_extract(NEW.sign_in, '$.state') = 'signed_in' AND (
    json_extract(NEW.sign_in, '$.method') != coalesce(
      json_extract(OLD.extra_charge_evidence, '$.sign_in.method'),
      json_extract(OLD.sign_in, '$.method')
    )
    OR json_extract(NEW.sign_in, '$.identity') != coalesce(
      json_extract(OLD.extra_charge_evidence, '$.sign_in.identity'),
      json_extract(OLD.sign_in, '$.identity')
    )
  ))
BEGIN
  DELETE FROM project_claude_copy_accounts WHERE account_id = NEW.id;
END;
