CREATE TABLE chats (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    repo_id TEXT REFERENCES repositories(id) ON DELETE SET NULL,
    provider TEXT NOT NULL,
    model TEXT,
    permission TEXT NOT NULL CHECK (permission IN ('read_only', 'write_checkout', 'write_worktree')),
    title TEXT NOT NULL,
    working_dir TEXT NOT NULL,
    worktree_branch TEXT,
    session_id TEXT,
    status TEXT NOT NULL CHECK (status IN ('idle', 'running', 'archived')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT
);

CREATE INDEX idx_chats_workspace_id ON chats (workspace_id);
CREATE INDEX idx_chats_status_updated ON chats (status, updated_at DESC);

CREATE TABLE chat_messages (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system')),
    text TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'sent', 'final')),
    turn_id TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (chat_id, seq)
);

CREATE INDEX idx_chat_messages_chat_seq ON chat_messages (chat_id, seq ASC);

CREATE TABLE chat_events (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (chat_id, seq)
);

CREATE INDEX idx_chat_events_chat_seq ON chat_events (chat_id, seq ASC);
