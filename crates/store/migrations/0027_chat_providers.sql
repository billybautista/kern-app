-- Every provider a chat has run with, in the order it first did. A chat can
-- switch provider between turns, so `chats.provider` alone only has the last.
CREATE TABLE chat_providers (
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    first_used_at TEXT NOT NULL,
    PRIMARY KEY (chat_id, provider)
);

INSERT INTO chat_providers (chat_id, provider, first_used_at)
SELECT id, provider, created_at FROM chats;
