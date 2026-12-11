-- A task of a plan whose dependency is blocked can go on without it, when the
-- user says so. Each row is one dependency the task no longer waits for.
CREATE TABLE plan_dependency_skips (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    dependency_key TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, dependency_key)
);
