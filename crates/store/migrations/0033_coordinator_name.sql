-- The planner that talks with the user is now the Coordinator. Only the
-- default name changes; a name the user chose stays.
UPDATE workspace_agents SET name = 'Coordinador' WHERE role = 'pm' AND name = 'PM';
