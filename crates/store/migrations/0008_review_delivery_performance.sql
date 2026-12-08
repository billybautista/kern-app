-- Findings, delivery revisions, execution keys and local performance.
-- Performance rows store identifiers and metrics only. Prompts, code and
-- secrets are never columns of agent_performance, and the workflow does not
-- read that table to choose a transition.

CREATE TABLE feature_steps_next (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_index INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    execution_key TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'done', 'failed', 'skipped')),
    output_json TEXT,
    findings_json TEXT,
    started_at TEXT,
    finished_at TEXT,
    UNIQUE (feature_id, step_id, cycle, execution_key)
);

INSERT INTO feature_steps_next (
    id, feature_id, step_index, step_id, cycle, execution_key, status,
    output_json, findings_json, started_at, finished_at
)
SELECT
    id, feature_id, step_index, step_id, cycle, '', status,
    output_json, findings_json, started_at, finished_at
FROM feature_steps;

DROP TABLE feature_steps;
ALTER TABLE feature_steps_next RENAME TO feature_steps;

CREATE INDEX idx_feature_steps_feature_id
    ON feature_steps (feature_id, step_index ASC, cycle ASC);

CREATE TABLE feature_step_repo_turns_next (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    execution_key TEXT NOT NULL DEFAULT '',
    repo_id TEXT NOT NULL,
    repo_name TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    permission TEXT NOT NULL CHECK (permission IN ('read', 'write')),
    status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'done', 'failed', 'uncertain')),
    prompt_text TEXT NOT NULL,
    output_json TEXT,
    findings_json TEXT,
    started_at TEXT,
    finished_at TEXT,
    UNIQUE (feature_id, step_id, cycle, execution_key, repo_id)
);

INSERT INTO feature_step_repo_turns_next (
    id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id,
    permission, status, prompt_text, output_json, findings_json, started_at, finished_at
)
SELECT
    id, feature_id, step_id, cycle, '', repo_id, repo_name, agent_id,
    permission, status, prompt_text, output_json, findings_json, started_at, finished_at
FROM feature_step_repo_turns;

DROP TABLE feature_step_repo_turns;
ALTER TABLE feature_step_repo_turns_next RENAME TO feature_step_repo_turns;

CREATE INDEX idx_feature_step_repo_turns_lookup
    ON feature_step_repo_turns (feature_id, step_id, cycle, execution_key);

CREATE TABLE feature_findings (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    finding_id TEXT NOT NULL,
    repo_id TEXT NOT NULL,
    file_path TEXT NOT NULL,
    category TEXT NOT NULL,
    title_normalized TEXT NOT NULL,
    human_resolution TEXT CHECK (human_resolution IS NULL OR human_resolution IN ('accepted', 'fix_required')),
    PRIMARY KEY (feature_id, finding_id)
);

CREATE TABLE feature_finding_observations (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL,
    finding_id TEXT NOT NULL,
    repo_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL,
    execution_key TEXT NOT NULL DEFAULT '',
    severity TEXT NOT NULL,
    line INTEGER NOT NULL,
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    recommendation TEXT NOT NULL,
    blocking INTEGER NOT NULL CHECK (blocking IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('open', 'closed')),
    decision TEXT,
    decision_reason TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (feature_id, finding_id, step_id, cycle, execution_key),
    FOREIGN KEY (feature_id, finding_id) REFERENCES feature_findings (feature_id, finding_id) ON DELETE CASCADE
);

CREATE INDEX idx_finding_observations_feature
    ON feature_finding_observations (feature_id, finding_id, cycle);

CREATE TABLE feature_finding_responses (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL,
    finding_id TEXT NOT NULL,
    cycle INTEGER NOT NULL,
    execution_key TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('fixed', 'disputed')),
    description TEXT NOT NULL,
    reproduction_test TEXT,
    reproduction_result TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (feature_id, finding_id, cycle, execution_key),
    FOREIGN KEY (feature_id, finding_id) REFERENCES feature_findings (feature_id, finding_id) ON DELETE CASCADE
);

CREATE TABLE feature_repair_attempts (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL,
    execution_key TEXT NOT NULL,
    stage TEXT NOT NULL CHECK (stage IN ('focused', 'rescue')),
    agent_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'done', 'failed')),
    findings_json TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    started_at TEXT,
    finished_at TEXT,
    UNIQUE (feature_id, execution_key)
);

CREATE TABLE feature_delivery_revisions (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    status TEXT NOT NULL CHECK (status IN ('active', 'confirmed', 'waived', 'superseded')),
    reason TEXT,
    waiver_reason TEXT,
    confirmation_pending INTEGER NOT NULL DEFAULT 0 CHECK (confirmation_pending IN (0, 1)),
    created_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, revision)
);

CREATE TABLE feature_checklist_items (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    criterion_id TEXT NOT NULL,
    repo_id TEXT,
    steps_json TEXT NOT NULL,
    expected_result TEXT NOT NULL,
    reason TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending', 'confirmed', 'rejected', 'waived')),
    detail TEXT,
    UNIQUE (feature_id, revision, criterion_id)
);

CREATE TABLE feature_pr_reconciliations (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    repo_id TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('apply_notice', 'clear_notice')),
    status TEXT NOT NULL CHECK (status IN ('pending', 'done')),
    notice_json TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (feature_id, revision, repo_id, pr_number, action)
);

CREATE TABLE feature_execution_cursors (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    execution_key TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    resume_step_index INTEGER NOT NULL,
    end_step_index INTEGER NOT NULL,
    visible_cycle INTEGER NOT NULL,
    kind TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'done')),
    updated_at TEXT NOT NULL
);

CREATE TABLE agent_performance (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    execution_key TEXT NOT NULL,
    run_key TEXT NOT NULL DEFAULT '',
    step_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT,
    role TEXT NOT NULL,
    repo_id TEXT,
    change_kind TEXT,
    verification_first_attempt INTEGER CHECK (
        verification_first_attempt IS NULL OR verification_first_attempt IN (0, 1)
    ),
    review_first_attempt INTEGER CHECK (
        review_first_attempt IS NULL OR review_first_attempt IN (0, 1)
    ),
    cycles INTEGER NOT NULL,
    execution_ms INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cache_read_tokens INTEGER,
    cache_write_tokens INTEGER,
    cost_usd REAL,
    created_at TEXT NOT NULL,
    UNIQUE (feature_id, execution_key)
);

CREATE INDEX idx_agent_performance_feature ON agent_performance (feature_id, role);
