CREATE TABLE feature_workflows (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    source TEXT NOT NULL,
    yaml TEXT NOT NULL,
    model_json TEXT NOT NULL,
    applied_at TEXT NOT NULL
);

CREATE TABLE feature_attachments (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('image', 'link', 'file')),
    name TEXT NOT NULL,
    location TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_feature_attachments_feature_id ON feature_attachments (feature_id);

CREATE TABLE feature_steps (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_index INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'done', 'failed', 'skipped')),
    output_json TEXT,
    findings_json TEXT,
    started_at TEXT,
    finished_at TEXT,
    UNIQUE (feature_id, step_id, cycle)
);

CREATE INDEX idx_feature_steps_feature_id ON feature_steps (feature_id, step_index ASC, cycle ASC);

CREATE TABLE feature_step_cycles (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    count INTEGER NOT NULL DEFAULT 0 CHECK (count >= 0),
    PRIMARY KEY (feature_id, step_id)
);

CREATE TABLE agent_sessions (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    repo_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    updated_at TEXT NOT NULL,
    UNIQUE (feature_id, agent_id, repo_id)
);

CREATE INDEX idx_agent_sessions_feature_id ON agent_sessions (feature_id);

CREATE TABLE feature_briefs (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    version INTEGER NOT NULL CHECK (version >= 1),
    brief_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    approved_at TEXT,
    UNIQUE (feature_id, version)
);

CREATE INDEX idx_feature_briefs_feature_id ON feature_briefs (feature_id, version ASC);

CREATE TABLE feature_brief_messages (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    role TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_feature_brief_messages_feature_id ON feature_brief_messages (feature_id, created_at ASC);

CREATE TABLE feature_checkout_snapshots (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    snapshots_json TEXT NOT NULL,
    captured_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, step_id, cycle)
);
