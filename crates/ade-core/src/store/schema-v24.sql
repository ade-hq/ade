-- Schema v22 already creates these tables. Preserve any existing Run data.
CREATE TABLE IF NOT EXISTS project_run_bindings (
    project_id TEXT PRIMARY KEY REFERENCES projects(id),
    data TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS project_runs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    terminal_id TEXT UNIQUE REFERENCES terminals(id) ON DELETE SET NULL,
    data TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS project_runs_by_project ON project_runs(project_id);

CREATE TABLE IF NOT EXISTS project_run_mail (
    run_id TEXT PRIMARY KEY REFERENCES project_runs(id),
    message_id TEXT UNIQUE NOT NULL REFERENCES messages(id) ON DELETE CASCADE
) STRICT;
