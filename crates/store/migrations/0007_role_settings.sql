-- Workspace role preferences and the effective assignments snapshotted onto a feature.
-- Secrets never land here: only provider ids, model ids and permission names.

CREATE TABLE workspace_role_settings (
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    role_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    model_id TEXT,
    permissions TEXT,
    PRIMARY KEY (workspace_id, role_id),
    CHECK (permissions IS NULL OR permissions IN ('read', 'write'))
);

CREATE TABLE feature_role_assignments (
    feature_id TEXT NOT NULL REFERENCES features(id) ON DELETE CASCADE,
    role_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    model_id TEXT,
    permissions TEXT,
    PRIMARY KEY (feature_id, role_id),
    CHECK (permissions IS NULL OR permissions IN ('read', 'write'))
);
