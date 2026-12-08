-- F-12e: the model of each task, its failed attempts and the global engine settings.
-- `attempts` counts the failed turns of the task in the current run; `escalated`
-- marks that the last attempt went up one size. A model chosen by the user lives in
-- its own table because it can be set before the task rows exist (at plan approval);
-- `plan_key` ties it to the plan it was chosen for.

ALTER TABLE feature_tasks ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE feature_tasks ADD COLUMN escalated INTEGER NOT NULL DEFAULT 0;

CREATE TABLE feature_task_models (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    plan_key TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT,
    PRIMARY KEY (feature_id, repo_id, task_id)
);

CREATE TABLE engine_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
