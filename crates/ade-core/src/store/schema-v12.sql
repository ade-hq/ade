-- Keep the existing journal, including any task_usage rows.
ALTER TABLE task_usage ADD COLUMN client TEXT;
ALTER TABLE task_usage ADD COLUMN reasoning_tokens INTEGER;

CREATE INDEX task_assignments_usage
  ON task_assignments(role_id, started_at DESC, id DESC)
  WHERE purpose IN ('work','review');
