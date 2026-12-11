-- Version 8 (core-ipc 16.4, handover.md 4.6): the handovers of a role to another client, model,
-- account or session. A row keeps the request's target and modes but never the owner's text:
-- owner_note_set says that there was one. roles.first_prompt (version 7) stays after the first
-- start as the role's brief (core-ipc 16.6), so this step changes nothing in roles.
CREATE TABLE role_handovers (
  id TEXT PRIMARY KEY,                    -- UUIDv7
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  op_id TEXT NOT NULL,                    -- the agent.relaunch that runs it
  confirm_op_id TEXT,                     -- the agent.handover_confirm admitted last for it
  kind TEXT NOT NULL CHECK (kind IN ('other_client','fresh_session')),
  from_generation INTEGER NOT NULL,
  to_generation INTEGER,                  -- set by the admission of generation n+1
  phase TEXT NOT NULL CHECK (phase IN ('waiting_idle','requesting_note','stopping','building',
                                       'confirming','starting','done','failed','cancelled')),
  phase_started_at INTEGER NOT NULL,
  deadline_at INTEGER,
  request TEXT NOT NULL,                  -- JSON: from and to (client, model, effort, account_id), note mode,
                                          -- note_timeout_ms, confirm, owner_note_set; never the owner's text
  note TEXT NOT NULL,                     -- JSON AdapterHandover.note
  parts TEXT NOT NULL DEFAULT '[]',       -- JSON AdapterHandoverPart[]
  pack_dir TEXT NOT NULL,                 -- canonical path of <worktree>/.adehq/handover/<id>
  pack_sha256 TEXT,
  pack_bytes INTEGER,
  pack_kept INTEGER NOT NULL DEFAULT 0 CHECK (pack_kept IN (0,1)),
  failure TEXT,                           -- JSON {code, phase, what}
  created_at INTEGER NOT NULL,
  ended_at INTEGER
) STRICT;
CREATE INDEX role_handovers_role ON role_handovers(role_id, created_at);
CREATE UNIQUE INDEX role_handovers_running ON role_handovers(role_id)
  WHERE phase NOT IN ('done','failed','cancelled');
