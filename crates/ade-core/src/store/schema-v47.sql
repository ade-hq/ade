CREATE TABLE default_limit_policy (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    used_percent INTEGER NOT NULL CHECK (used_percent BETWEEN 1 AND 100),
    auto_move INTEGER NOT NULL CHECK (auto_move IN (0, 1))
) STRICT;

INSERT INTO default_limit_policy VALUES (1, 0, 99, 1);

CREATE TABLE project_limit_policy (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    used_percent INTEGER CHECK (used_percent BETWEEN 1 AND 100),
    auto_move INTEGER CHECK (auto_move IN (0, 1)),
    CHECK ((used_percent IS NULL) = (auto_move IS NULL))
) STRICT;

INSERT INTO project_limit_policy (project_id, revision, used_percent, auto_move)
SELECT project_id, 1, 99, 0 FROM project_account_settings WHERE auto_move = 0;

CREATE TABLE project_threshold_stops (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    stopped_at INTEGER NOT NULL,
    stop TEXT NOT NULL CHECK (json_valid(stop)),
    windows TEXT NOT NULL CHECK (json_valid(windows)),
    PRIMARY KEY (project_id, account_id)
) STRICT;
