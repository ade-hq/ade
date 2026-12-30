CREATE TABLE project_memory_sources (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    role_id TEXT REFERENCES roles(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT 0 CHECK (created IN (0, 1))
);
CREATE UNIQUE INDEX project_memory_path
    ON project_memory_sources (project_id, coalesce(role_id, ''), path);
