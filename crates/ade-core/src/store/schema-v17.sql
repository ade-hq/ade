CREATE TABLE sprints (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    record TEXT NOT NULL CHECK (json_valid(record))
) STRICT;
CREATE INDEX sprints_project ON sprints(project_id, id);
CREATE UNIQUE INDEX sprints_one_active ON sprints(project_id)
    WHERE json_extract(record, '$.state') = 'active';

CREATE TABLE sprint_events (
    n INTEGER PRIMARY KEY,
    sprint_id TEXT NOT NULL REFERENCES sprints(id),
    event TEXT NOT NULL CHECK (json_valid(event))
) STRICT;
CREATE INDEX sprint_events_order ON sprint_events(sprint_id, n);

UPDATE tasks SET board = json_set(board,
    '$.legacy_sprint_id', json_extract(board, '$.sprint_id'),
    '$.sprint_id', NULL)
WHERE json_type(board, '$.sprint_id') = 'text';
CREATE INDEX tasks_sprint ON tasks(project_id, json_extract(board, '$.sprint_id'), id)
    WHERE json_extract(board, '$.sprint_id') IS NOT NULL;
