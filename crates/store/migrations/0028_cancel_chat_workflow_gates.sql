-- Tasks of a session with a chat start from its plan: nobody has to pick a
-- workflow by hand, so the "choose workflow" approvals left pending by earlier
-- versions are closed.
UPDATE human_tasks
SET status = 'cancelled', resolved_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE status = 'pending'
  AND step = 'workflow'
  AND kind = 'approval'
  AND feature_id IN (
      SELECT thread_tasks.feature_id
      FROM thread_tasks
      JOIN threads ON threads.id = thread_tasks.thread_id
      WHERE threads.chat_id IS NOT NULL
  );
