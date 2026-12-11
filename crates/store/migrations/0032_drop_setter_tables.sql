-- Kern no longer runs the Setter: a task's brief comes from the plan the user
-- confirmed. Nothing adjusts briefs or snapshots the Setter's provider anymore.
DROP TABLE IF EXISTS feature_brief_messages;
DROP TABLE IF EXISTS feature_role_assignments;
