-- What a project knows: a context written by the user, notes, and memories the
-- agents propose and the user accepts.
CREATE TABLE project_context (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE project_notes (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    -- 1 when the agents of the project read it.
    shared INTEGER NOT NULL DEFAULT 0 CHECK (shared IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX project_notes_by_project ON project_notes(project_id, updated_at);

CREATE TABLE project_memories (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('proposed', 'accepted')),
    source_chat_id TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX project_memories_by_project ON project_memories(project_id, created_at);
