ALTER TABLE features ADD COLUMN workflow_started_at TEXT;

UPDATE features
SET workflow_started_at = updated_at
WHERE workflow_started_at IS NULL
  AND (
    status IN ('completed', 'failed')
    OR EXISTS (
      SELECT 1 FROM feature_steps fs
      WHERE fs.feature_id = features.id
    )
  );

ALTER TABLE human_tasks ADD COLUMN logical_key TEXT;

CREATE INDEX idx_human_tasks_feature_logical_key
    ON human_tasks (feature_id, logical_key);

CREATE UNIQUE INDEX idx_human_tasks_pending_logical_key
    ON human_tasks (feature_id, logical_key)
    WHERE status = 'pending' AND logical_key IS NOT NULL;

ALTER TABLE feature_brief_messages ADD COLUMN source_task_id TEXT;
ALTER TABLE feature_brief_messages ADD COLUMN consumed_by_version INTEGER;

UPDATE feature_brief_messages
SET consumed_by_version = version + 1
WHERE role = 'user'
  AND consumed_by_version IS NULL
  AND EXISTS (
    SELECT 1 FROM feature_briefs fb
    WHERE fb.feature_id = feature_brief_messages.feature_id
      AND fb.version > feature_brief_messages.version
  );

CREATE UNIQUE INDEX idx_feature_brief_messages_source_task
    ON feature_brief_messages (feature_id, source_task_id)
    WHERE source_task_id IS NOT NULL;

CREATE TABLE feature_step_repo_turns (
    id TEXT PRIMARY KEY NOT NULL,
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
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
    UNIQUE (feature_id, step_id, cycle, repo_id)
);

CREATE INDEX idx_feature_step_repo_turns_lookup
    ON feature_step_repo_turns (feature_id, step_id, cycle);
