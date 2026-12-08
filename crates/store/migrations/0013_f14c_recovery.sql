-- F-14c: a write turn interrupted by a crash or a pause runs again.
-- `recoveries` counts the automatic recoveries of the turn so one that kills
-- kernd every time cannot loop; `interrupted` keeps that the worktree may hold
-- part of its work until the turn finishes.

ALTER TABLE feature_step_repo_turns ADD COLUMN recoveries INTEGER NOT NULL DEFAULT 0;
ALTER TABLE feature_step_repo_turns ADD COLUMN interrupted INTEGER NOT NULL DEFAULT 0;
