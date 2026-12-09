-- F-16a: a session (`threads`) keeps a versioned backlog and, once its tasks are
-- delivered together, an integration branch.

CREATE TABLE thread_backlogs (
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    items_json TEXT NOT NULL,
    approved_at TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (thread_id, version)
);

ALTER TABLE threads ADD COLUMN integration_branch TEXT;
