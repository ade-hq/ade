-- Version 7 (core-ipc 15.4, projects.md 9): the creations of new local projects, a role's first prompt and
-- its standing fields. From this version projects.agent_mode is the source of a project's mode: until
-- now the sandbox project was team by its origin, so its column is made to say so, and every other
-- project keeps the value it has (single).
CREATE TABLE project_creations (
  id TEXT PRIMARY KEY,                 -- the op_id of the first project.create; the key in the commit trailer
  op_id TEXT NOT NULL,                 -- the latest create, choose_account or cancel
  key TEXT NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('new','folder')),
  path TEXT NOT NULL,                  -- display path of the target
  canonical_path TEXT NOT NULL,
  agent_mode TEXT NOT NULL CHECK (agent_mode IN ('single','team')),
  plan TEXT NOT NULL,                  -- JSON ProjectCreatePlan; prompts only as SHA-256
  plan_hash TEXT NOT NULL,
  args TEXT,                           -- JSON ProjectCreateArgs with prompts; NULL once done, cancelled or dismissed
  steps TEXT NOT NULL,                 -- JSON journal, projects.md 7.1: substep states, first commit,
                                       -- child op_ids, role ids, undo items
  project_id TEXT REFERENCES projects(id),
  state TEXT NOT NULL CHECK (state IN ('running','cancelling','failed','cancelled','done')),
  failure TEXT,                        -- JSON {step, error, next}
  left_paths TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  dismissed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX project_creations_live_target ON project_creations(canonical_path)
  WHERE state IN ('running','cancelling','failed') AND dismissed_at IS NULL;
ALTER TABLE roles ADD COLUMN first_prompt TEXT;  -- cleared by the admission of the role's first start
ALTER TABLE roles ADD COLUMN standing TEXT;      -- JSON {area, reason} or NULL
UPDATE projects SET agent_mode = 'team' WHERE json_extract(origin, '$.kind') = 'sandbox';
