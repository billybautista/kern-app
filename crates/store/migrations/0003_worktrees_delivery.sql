CREATE TABLE feature_worktrees (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    branch TEXT NOT NULL,
    base_branch TEXT NOT NULL,
    base_sha TEXT NOT NULL,
    manifest_fingerprint TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('active', 'removed', 'kept')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (feature_id, repo_id)
);

CREATE INDEX idx_feature_worktrees_feature_id ON feature_worktrees (feature_id);

CREATE TABLE feature_deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    step_key TEXT NOT NULL,
    commit_message TEXT,
    pr_title TEXT,
    pr_body TEXT,
    commit_sha TEXT,
    pushed_sha TEXT,
    pr_number INTEGER,
    pr_url TEXT,
    stage TEXT NOT NULL DEFAULT 'pending',
    updated_at TEXT NOT NULL,
    UNIQUE (feature_id, repo_id, step_key)
);

CREATE INDEX idx_feature_deliveries_feature_id ON feature_deliveries (feature_id);
