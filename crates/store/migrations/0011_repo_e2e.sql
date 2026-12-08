-- F-12b: optional end-to-end suite command per repository.
ALTER TABLE repositories ADD COLUMN cmd_e2e TEXT;
