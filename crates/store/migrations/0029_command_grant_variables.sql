-- A feature-wide grant covers only the variable names the user saw. Older
-- grants recorded none, so they ask again once.
ALTER TABLE feature_command_grants ADD COLUMN variables_json TEXT NOT NULL DEFAULT '[]';
