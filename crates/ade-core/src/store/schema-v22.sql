ALTER TABLE roles ADD COLUMN idle_compaction INTEGER NOT NULL DEFAULT 0;
ALTER TABLE roles ADD COLUMN restart_path TEXT;
ALTER TABLE roles ADD COLUMN corrections_path TEXT;

CREATE TABLE project_compaction_settings (
  project_id TEXT PRIMARY KEY REFERENCES projects(id),
  rule_paths TEXT NOT NULL,
  decisions_path TEXT,
  records_directory TEXT
);
