-- How strictly agents work (strictness.md 8).
-- JSON {step, own?, by, at}, the person's choice for the whole project. NULL: none chosen.
ALTER TABLE projects ADD COLUMN strictness TEXT;
-- The same for one task. NULL: the parent's, else its branch's, else the project's.
ALTER TABLE tasks ADD COLUMN strictness TEXT;
-- JSON {branch, remote}, where this task is merged. NULL: the parent's, else the policy's.
ALTER TABLE tasks ADD COLUMN target TEXT;
-- JSON, the step as the brief had it, with who chose it and when. NULL: none counted.
ALTER TABLE task_assignments ADD COLUMN strictness TEXT;
CREATE TABLE branch_strictness (
  project_id TEXT NOT NULL REFERENCES projects(id), branch TEXT NOT NULL, strictness TEXT NOT NULL,
  PRIMARY KEY (project_id, branch)
) STRICT;
