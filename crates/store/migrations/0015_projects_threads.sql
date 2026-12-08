-- F-18a: projects group the threads of a workspace. A thread is one conversation
-- (`chat_id`), one task (`feature_id`) or both, and never more than one task.
-- `task_context` is the conversation as it was when the task was created from it.
--
-- Existing rows reuse ids that are already unique: the General project takes the id
-- of its workspace and each thread the id of its chat or feature. A chat without a
-- workspace has no project to go to, so it stays reachable only through `chat.list`.

CREATE TABLE projects (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    goal TEXT,
    is_general INTEGER NOT NULL DEFAULT 0 CHECK (is_general IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX idx_projects_workspace ON projects (workspace_id);
CREATE UNIQUE INDEX idx_projects_one_general ON projects (workspace_id) WHERE is_general = 1;

CREATE TABLE threads (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    chat_id TEXT UNIQUE REFERENCES chats(id) ON DELETE SET NULL,
    feature_id TEXT UNIQUE REFERENCES features(id) ON DELETE CASCADE,
    task_context TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_threads_project ON threads (project_id);

INSERT INTO projects (id, workspace_id, name, goal, is_general, created_at, updated_at)
SELECT id, id, 'General', NULL, 1, created_at, created_at FROM workspaces;

INSERT INTO threads (id, project_id, chat_id, feature_id, task_context, created_at)
SELECT id, workspace_id, id, NULL, NULL, created_at FROM chats WHERE workspace_id IS NOT NULL;

INSERT INTO threads (id, project_id, chat_id, feature_id, task_context, created_at)
SELECT id, workspace_id, NULL, id, NULL, created_at FROM features;
