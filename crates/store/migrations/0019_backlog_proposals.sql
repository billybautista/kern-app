-- F-16b: a version of a backlog also keeps what the orchestrator said about it
-- (summary, questions, stages), and a workspace limits the size of a task.

ALTER TABLE thread_backlogs ADD COLUMN notes_json TEXT NOT NULL DEFAULT '{}';

ALTER TABLE workspaces ADD COLUMN max_task_criteria INTEGER NOT NULL DEFAULT 6;
