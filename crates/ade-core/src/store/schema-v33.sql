-- Who wrote a role's saved account (accounts.md 3.4). NULL: not known to be the person's choice,
-- as for every row from before this column.
ALTER TABLE role_accounts ADD COLUMN chosen_by TEXT
  CHECK (chosen_by IS NULL OR chosen_by = 'person');
