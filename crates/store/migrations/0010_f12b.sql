-- F-12b: workflow drafts, plans, delegated commands, evidence, retry budget,
-- local setup, service permission, and test-user names.
-- Values of test users and command environments never land in these tables.

CREATE TABLE feature_workflow_drafts (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    brief_version INTEGER NOT NULL CHECK (brief_version >= 1),
    template_id TEXT NOT NULL,
    yaml TEXT NOT NULL,
    rationale TEXT NOT NULL,
    assignments_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE feature_plans (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    plan_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, step_id, cycle)
);

CREATE TABLE feature_delegated_commands (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    repo_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    purpose TEXT NOT NULL,
    command TEXT NOT NULL,
    variable_names_json TEXT NOT NULL,
    criteria_json TEXT NOT NULL,
    status TEXT NOT NULL,
    decision TEXT,
    exit_code INTEGER,
    output_text TEXT,
    logical_key TEXT,
    created_at TEXT NOT NULL,
    finished_at TEXT,
    UNIQUE (feature_id, request_id)
);

CREATE INDEX idx_feature_delegated_commands_feature
    ON feature_delegated_commands (feature_id, step_id, cycle);

CREATE TABLE feature_command_grants (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    purpose TEXT NOT NULL,
    granted_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, repo_id, purpose)
);

CREATE TABLE feature_verification_results (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    check_name TEXT,
    command TEXT,
    status TEXT NOT NULL,
    diagnosis TEXT,
    log_ref TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_feature_verification_results_lookup
    ON feature_verification_results (feature_id, step_id, cycle);

CREATE TABLE feature_criterion_evidence (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    criterion_id TEXT NOT NULL,
    repo_id TEXT,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    status TEXT NOT NULL,
    steps_text TEXT,
    expected_text TEXT,
    reason TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_feature_criterion_evidence_lookup
    ON feature_criterion_evidence (feature_id, criterion_id, cycle);

CREATE TABLE feature_step_budgets (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    same_count INTEGER NOT NULL DEFAULT 0 CHECK (same_count >= 0),
    distinct_count INTEGER NOT NULL DEFAULT 0 CHECK (distinct_count >= 0),
    last_fingerprint TEXT NOT NULL DEFAULT '',
    last_failures_json TEXT NOT NULL DEFAULT '[]',
    blocked INTEGER NOT NULL DEFAULT 0 CHECK (blocked IN (0, 1)),
    repair_step_id TEXT,
    cause TEXT,
    PRIMARY KEY (feature_id, step_id)
);

CREATE TABLE feature_setup_runs (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    setup_key TEXT NOT NULL,
    consumer_step TEXT NOT NULL,
    status TEXT NOT NULL,
    log_text TEXT,
    finished_at TEXT,
    PRIMARY KEY (feature_id, setup_key)
);

CREATE TABLE feature_service_permissions (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    host TEXT,
    decided_at TEXT NOT NULL
);

CREATE TABLE workspace_test_users (
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    PRIMARY KEY (workspace_id, name)
);
