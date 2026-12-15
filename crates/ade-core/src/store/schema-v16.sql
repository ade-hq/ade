ALTER TABLE tasks ADD COLUMN board TEXT NOT NULL
  DEFAULT '{"status":"backlog","position":0,"assignees":[],"labels":[],"sprint_id":null,"archived_at":null}'
  CHECK (json_valid(board));
UPDATE tasks SET board = json_set(board, '$.status', 'done') WHERE state = 'closed';
