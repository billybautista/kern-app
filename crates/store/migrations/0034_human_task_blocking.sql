-- A human task either stops its feature until it is answered (the default) or
-- waits on the side while the feature goes on with a stated assumption.
ALTER TABLE human_tasks ADD COLUMN blocking INTEGER NOT NULL DEFAULT 1;
