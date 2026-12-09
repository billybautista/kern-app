CREATE TABLE thread_integration_state (
    thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    verified_json TEXT,
    pending_json TEXT
);
