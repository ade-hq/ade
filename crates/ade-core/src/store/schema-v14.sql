-- Clone recovery uses its own project creation kind (projects.md 7.2 and 9).
CREATE TABLE project_creations_next (
  id TEXT PRIMARY KEY,
  op_id TEXT NOT NULL,
  key TEXT NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('new','folder','clone')),
  path TEXT NOT NULL,
  canonical_path TEXT NOT NULL,
  agent_mode TEXT NOT NULL CHECK (agent_mode IN ('single','team')),
  plan TEXT NOT NULL,
  plan_hash TEXT NOT NULL,
  args TEXT,
  steps TEXT NOT NULL,
  project_id TEXT REFERENCES projects(id),
  state TEXT NOT NULL CHECK (state IN ('running','cancelling','failed','cancelled','done')),
  failure TEXT,
  left_paths TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  dismissed_at INTEGER
) STRICT;

INSERT INTO project_creations_next (
  id, op_id, key, name, kind, path, canonical_path, agent_mode, plan, plan_hash,
  args, steps, project_id, state, failure, left_paths, created_at, updated_at, dismissed_at
)
SELECT id, op_id, key, name, kind, path, canonical_path, agent_mode, plan, plan_hash,
       args, steps, project_id, state, failure, left_paths, created_at, updated_at, dismissed_at
FROM project_creations;

DROP TABLE project_creations;
ALTER TABLE project_creations_next RENAME TO project_creations;
CREATE UNIQUE INDEX project_creations_live_target ON project_creations(canonical_path)
  WHERE state IN ('running','cancelling','failed') AND dismissed_at IS NULL;
