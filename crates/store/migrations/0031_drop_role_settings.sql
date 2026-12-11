-- The team of a workspace replaced per-role preferences: each agent carries
-- its own chain of models, so the old workspace role settings go away.
DROP TABLE IF EXISTS workspace_role_settings;
