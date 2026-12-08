-- F-12d: the tasks of each repository plan and their progress.
-- `plan_key` identifies the plan the rows came from: a new plan replaces the
-- rows, the same plan keeps its progress.

CREATE TABLE feature_tasks (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    title TEXT NOT NULL,
    size TEXT NOT NULL CHECK (size IN ('small', 'normal', 'delicate')),
    status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'done', 'failed')),
    summary TEXT,
    plan_key TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    PRIMARY KEY (feature_id, repo_id, task_id)
);

CREATE INDEX idx_feature_tasks_feature ON feature_tasks (feature_id, repo_id, position);
