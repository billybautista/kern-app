-- Workflow of a project. NULL keeps the built-in default.
ALTER TABLE projects ADD COLUMN workflow_yaml TEXT;

-- What the user decided about the size of a loose task.
CREATE TABLE feature_sizes (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    chosen_size TEXT CHECK (chosen_size IN ('small', 'normal', 'large')),
    -- Set while the user asked to split the task: the backlog version at that moment.
    split_after_version INTEGER
);

-- A small task that became normal, once per brief version.
CREATE TABLE feature_size_promotions (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    brief_version INTEGER NOT NULL CHECK (brief_version >= 1),
    reasons_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, brief_version)
);

-- Each brief and plan pair shown for the single approval of a normal task.
CREATE TABLE feature_plan_reviews (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    brief_version INTEGER NOT NULL CHECK (brief_version >= 1),
    comment_count INTEGER NOT NULL,
    plan_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, revision)
);

-- Changes the user asked on the plan, keyed by the decision that carried them.
CREATE TABLE feature_plan_comments (
    task_id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL
);
