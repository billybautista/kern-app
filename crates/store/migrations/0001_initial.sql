CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    root_path TEXT,
    next_feature_seq INTEGER NOT NULL DEFAULT 1 CHECK (next_feature_seq >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE repositories (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    stack TEXT NOT NULL,
    package_manager TEXT,
    cmd_install TEXT,
    cmd_lint TEXT,
    cmd_typecheck TEXT,
    cmd_test TEXT,
    cmd_build TEXT,
    cmd_start TEXT,
    port INTEGER CHECK (port IS NULL OR (port BETWEEN 1 AND 65535)),
    env_files_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (workspace_id, name),
    UNIQUE (workspace_id, path)
);

CREATE INDEX idx_repositories_workspace_id ON repositories (workspace_id);

CREATE TABLE features (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    readable_id TEXT NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL,
    current_step TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (workspace_id, readable_id)
);

CREATE INDEX idx_features_workspace_id ON features (workspace_id);

CREATE TABLE feature_events (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (feature_id, seq)
);

CREATE INDEX idx_feature_events_feature_id ON feature_events (feature_id);

CREATE TRIGGER trg_feature_events_no_update
BEFORE UPDATE ON feature_events
BEGIN
    SELECT RAISE(ABORT, 'feature_events is append-only');
END;

CREATE TRIGGER trg_feature_events_no_delete
BEFORE DELETE ON feature_events
WHEN EXISTS (SELECT 1 FROM features WHERE id = OLD.feature_id)
BEGIN
    SELECT RAISE(ABORT, 'feature_events is append-only');
END;

CREATE TABLE time_intervals (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('active', 'human_wait', 'manual_pause', 'tech_blocked', 'interrupted')),
    started_at TEXT NOT NULL,
    ended_at TEXT,
    last_heartbeat_at TEXT
);

CREATE INDEX idx_time_intervals_feature_id ON time_intervals (feature_id);

CREATE UNIQUE INDEX idx_time_intervals_one_open_per_feature
    ON time_intervals (feature_id)
    WHERE ended_at IS NULL;
