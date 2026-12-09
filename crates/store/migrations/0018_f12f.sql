-- F-12f: fix tasks born from review findings, usage per task and the
-- corrections a Reviewer makes during its review.

-- NULL for the tasks of a plan.
ALTER TABLE feature_tasks ADD COLUMN finding_id TEXT;

ALTER TABLE agent_performance ADD COLUMN task_id TEXT;

-- One correction per repository and review run. `head_sha` and `tree` are the
-- worktree before it, so an interrupted or rejected correction can be undone.
CREATE TABLE review_fixes (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    cycle INTEGER NOT NULL CHECK (cycle >= 1),
    execution_key TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('running', 'applied', 'discarded')),
    head_sha TEXT NOT NULL,
    tree TEXT NOT NULL,
    fixed_json TEXT NOT NULL DEFAULT '[]',
    reason TEXT,
    PRIMARY KEY (feature_id, repo_id, step_id, cycle, execution_key)
);
