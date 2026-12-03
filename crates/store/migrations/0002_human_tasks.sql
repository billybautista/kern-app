CREATE TABLE human_tasks (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (
        kind IN (
            'question',
            'approval',
            'permission',
            'missing_setup',
            'manual_verification',
            'delivery_approval',
            'technical_block'
        )
    ),
    title TEXT NOT NULL,
    instructions_md TEXT NOT NULL,
    options_json TEXT NOT NULL DEFAULT '[]',
    expected_response TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('pending', 'resolved', 'cancelled')),
    response_json TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX idx_human_tasks_feature_id ON human_tasks (feature_id);
CREATE INDEX idx_human_tasks_status_created
    ON human_tasks (status, created_at ASC, id ASC);
