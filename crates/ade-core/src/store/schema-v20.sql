-- Unattended role recovery (recovery.md, ADE-274). Every switch is off and
-- the authority is `none` for a role without a row, so the migration adds no
-- rows and changes nothing for existing roles.
CREATE TABLE role_recovery (
  role_id TEXT PRIMARY KEY REFERENCES roles(id) ON DELETE CASCADE,
  on_reboot INTEGER NOT NULL CHECK (on_reboot IN (0, 1)),
  on_reset INTEGER NOT NULL CHECK (on_reset IN (0, 1)),
  on_crash INTEGER NOT NULL CHECK (on_crash IN (0, 1)),
  -- Ends before the last enablement do not qualify (recovery.md, owner policy).
  armed_at INTEGER NOT NULL,
  pm_role_id TEXT REFERENCES roles(id) ON DELETE SET NULL,
  authority TEXT NOT NULL CHECK (authority IN ('none', 'ade', 'duty', 'outside')),
  revision INTEGER NOT NULL CHECK (revision >= 0),
  -- The duty role whose `agent.relaunch` may ask for this role's recovery
  -- while the authority is `duty`; without one, no duty request is admitted.
  duty_role_id TEXT REFERENCES roles(id) ON DELETE SET NULL,
  -- The vendor session an outside launcher owns: ADE fences every launch of it.
  outside_client TEXT,
  outside_session TEXT,
  updated_at INTEGER NOT NULL,
  CHECK ((authority = 'outside') = (outside_client IS NOT NULL AND outside_session IS NOT NULL))
) STRICT;

CREATE INDEX role_recovery_outside ON role_recovery(outside_client, outside_session)
  WHERE authority = 'outside';

-- Role generations that were running when an orderly core stop began to drain
-- them. The next start consumes each once.
CREATE TABLE recovery_drains (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  recorded_at INTEGER NOT NULL,
  -- The binding sat at its limit when the drain began: the stop that follows
  -- clears the binding's limit, and a limit stop takes precedence.
  at_limit INTEGER NOT NULL DEFAULT 0 CHECK (at_limit IN (0, 1)),
  PRIMARY KEY (terminal_id, generation),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;

-- What decides a generation's qualifying end, recorded for that generation
-- before anything clears it: an explicit stop, removal or reap admitted for it
-- (even when the process had already exited), and a verified limit the
-- adapter held when the generation ended.
CREATE TABLE recovery_marks (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  stop_reason TEXT,
  at_limit INTEGER NOT NULL DEFAULT 0 CHECK (at_limit IN (0, 1)),
  resets_at INTEGER,
  recorded_at INTEGER NOT NULL,
  PRIMARY KEY (terminal_id, generation),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;

CREATE TABLE recovery_episodes (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  -- The generation whose qualifying end opened the episode.
  generation INTEGER NOT NULL,
  -- The episode's newest generation: the next attempt resumes after it.
  current_generation INTEGER NOT NULL,
  cause TEXT NOT NULL CHECK (cause IN ('reboot', 'reset', 'crash')),
  state TEXT NOT NULL CHECK (state IN
    ('waiting', 'starting', 'verifying', 'watching', 'recovered', 'failed', 'cancelled')),
  revision INTEGER NOT NULL,
  attempts INTEGER NOT NULL CHECK (attempts BETWEEN 0 AND 3),
  session_client TEXT,
  session_id TEXT,
  account_id TEXT,
  wait_reason TEXT,
  wait_due_at INTEGER,
  -- The start of a wait without usable evidence, and the probe step within it.
  wait_started_at INTEGER,
  probe INTEGER NOT NULL DEFAULT 0,
  -- When the wait last looked at its account: a newer reading or account
  -- change wakes it before its due time.
  checked_at INTEGER,
  due_at INTEGER,
  deadline_at INTEGER NOT NULL,
  op_id TEXT,
  target_generation INTEGER,
  confirmed_at INTEGER,
  reason TEXT,
  mail_id TEXT,
  notice_id TEXT,
  notified_at INTEGER,
  opened_at INTEGER NOT NULL,
  closed_at INTEGER,
  UNIQUE (role_id, generation)
) STRICT;

CREATE INDEX recovery_episodes_open ON recovery_episodes(role_id) WHERE closed_at IS NULL;
CREATE INDEX recovery_episodes_crash ON recovery_episodes(role_id) WHERE cause = 'crash';

CREATE TABLE recovery_history (
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  project_id TEXT NOT NULL,
  episode_id TEXT,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  source TEXT NOT NULL CHECK (source IN ('core', 'owner', 'duty')),
  cause TEXT,
  from_generation INTEGER,
  to_generation INTEGER,
  account_id TEXT,
  reason TEXT,
  due_at INTEGER,
  op_id TEXT,
  PRIMARY KEY (role_id, seq)
) STRICT;

-- The rolling crash budget counts admitted launches by their time.
CREATE INDEX recovery_history_attempts ON recovery_history(role_id, at) WHERE kind = 'attempt';
