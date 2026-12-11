-- The team of a workspace: agents the user creates, each with a role, an
-- ordered chain of models (the first is the primary, the rest fallbacks) and
-- its own rules. Projects add rules per agent. Only names, provider ids and
-- model ids land here, never secrets.
CREATE TABLE workspace_agents (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('pm', 'tech_lead', 'dev')),
    specialty TEXT NOT NULL DEFAULT '',
    rules_json TEXT NOT NULL DEFAULT '[]',
    model_chain_json TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX workspace_agents_by_workspace ON workspace_agents(workspace_id, role, position);

CREATE TABLE project_agent_rules (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL REFERENCES workspace_agents(id) ON DELETE CASCADE,
    rules_json TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (project_id, agent_id)
);
