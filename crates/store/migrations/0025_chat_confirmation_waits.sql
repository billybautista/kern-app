-- Chats where Kern asked about uncommitted changes before a solo task and
-- waits for the user's answer. Survives a restart of the daemon.
CREATE TABLE chat_confirmation_waits (
    chat_id TEXT PRIMARY KEY NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL
);
