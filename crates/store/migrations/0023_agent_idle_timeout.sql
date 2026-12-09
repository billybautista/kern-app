-- Seconds without agent activity before a turn is stopped. It has to stay above the
-- fixed 120 s warning.
ALTER TABLE workspaces ADD COLUMN agent_idle_timeout_seconds INTEGER NOT NULL DEFAULT 600
    CHECK (agent_idle_timeout_seconds > 120);
