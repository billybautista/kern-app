-- F-18g: a project has its own repositories and a thread (a session for the user) takes
-- any number of tasks, in order.
--
-- A project could use every repository of its workspace, so it starts with all of them.
-- `thread_tasks.context` is the conversation as it was when that task was created.

CREATE TABLE project_repositories (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, repo_id)
);

CREATE INDEX idx_project_repositories_repo ON project_repositories (repo_id);

INSERT INTO project_repositories (project_id, repo_id)
SELECT p.id, r.id FROM projects p JOIN repositories r ON r.workspace_id = p.workspace_id;

-- SQLite cannot drop a UNIQUE column, so the table is rebuilt without `feature_id`.
CREATE TABLE threads_rebuilt (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    chat_id TEXT UNIQUE REFERENCES chats(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);

INSERT INTO threads_rebuilt (id, project_id, chat_id, created_at)
SELECT id, project_id, chat_id, created_at FROM threads;

-- Renaming `threads_rebuilt` below also updates this reference.
CREATE TABLE thread_tasks (
    feature_id TEXT PRIMARY KEY NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL REFERENCES threads_rebuilt(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    context TEXT,
    UNIQUE (thread_id, position)
);

INSERT INTO thread_tasks (feature_id, thread_id, position, context)
SELECT feature_id, id, 1, task_context FROM threads WHERE feature_id IS NOT NULL;

DROP TABLE threads;
ALTER TABLE threads_rebuilt RENAME TO threads;
CREATE INDEX idx_threads_project ON threads (project_id);
