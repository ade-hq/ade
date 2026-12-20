CREATE TABLE owner_proposals (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL,
    area TEXT NOT NULL,
    asked_by TEXT NOT NULL CHECK(json_valid(asked_by)),
    created_at TEXT NOT NULL,
    current_round INTEGER NOT NULL,
    FOREIGN KEY (id, current_round) REFERENCES owner_proposal_rounds(proposal_id, number)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE INDEX owner_proposals_project ON owner_proposals(project_id);

CREATE TABLE owner_proposal_rounds (
    proposal_id TEXT NOT NULL REFERENCES owner_proposals(id),
    number INTEGER NOT NULL CHECK(number BETWEEN 1 AND 4294967295),
    submitted_at TEXT NOT NULL,
    description TEXT NOT NULL,
    options TEXT NOT NULL CHECK(json_valid(options)),
    links TEXT NOT NULL CHECK(json_valid(links)),
    PRIMARY KEY (proposal_id, number)
) STRICT;

CREATE TABLE owner_proposal_verdicts (
    proposal_id TEXT NOT NULL,
    round INTEGER NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4294967295),
    option_id TEXT NOT NULL,
    words TEXT NOT NULL,
    at TEXT NOT NULL,
    actor TEXT NOT NULL CHECK(json_valid(actor)),
    PRIMARY KEY (proposal_id, round, revision),
    FOREIGN KEY (proposal_id, round) REFERENCES owner_proposal_rounds(proposal_id, number)
) STRICT;

CREATE TABLE owner_proposal_media (
    id TEXT PRIMARY KEY,
    proposal_id TEXT NOT NULL,
    round INTEGER NOT NULL,
    position INTEGER NOT NULL,
    metadata TEXT NOT NULL CHECK(json_valid(metadata)),
    UNIQUE (proposal_id, round, position),
    FOREIGN KEY (proposal_id, round) REFERENCES owner_proposal_rounds(proposal_id, number)
) STRICT;

CREATE TABLE owner_decisions (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    date TEXT NOT NULL,
    created_at TEXT NOT NULL,
    replaces TEXT UNIQUE,
    legacy_id TEXT,
    withdrawn INTEGER NOT NULL CHECK(withdrawn IN (0, 1)),
    data TEXT NOT NULL CHECK(json_valid(data)),
    UNIQUE (project_id, id),
    UNIQUE (project_id, legacy_id),
    FOREIGN KEY (project_id, replaces) REFERENCES owner_decisions(project_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE INDEX owner_decisions_project ON owner_decisions(project_id, date DESC, id DESC);

CREATE TABLE owner_pages_imports (
    project_id TEXT NOT NULL REFERENCES projects(id),
    source_kind TEXT NOT NULL CHECK(source_kind IN ('decisions', 'proposals')),
    imported_at TEXT NOT NULL,
    PRIMARY KEY (project_id, source_kind)
) STRICT;

CREATE TABLE owner_proposal_verdict_mail (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    payload TEXT NOT NULL CHECK(json_valid(payload))
) STRICT;

CREATE VIEW messages_with_verdict AS
SELECT messages.*, verdict.payload AS proposal_verdict
FROM messages LEFT JOIN owner_proposal_verdict_mail verdict ON verdict.message_id = messages.id;
