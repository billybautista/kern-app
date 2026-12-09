//! The versions of the backlog of a session. Items are stored as JSON: the
//! engine owns their shape and validates them before they get here.

use sqlx::FromRow;

use crate::db::{Store, now_rfc3339};
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct BacklogRecord {
    pub thread_id: String,
    pub version: i64,
    pub items_json: String,
    pub notes_json: String,
    pub approved_at: Option<String>,
    pub created_at: String,
}

impl Store {
    /// Saves a new version, after the ones the session already has.
    pub async fn save_thread_backlog(
        &self,
        thread_id: &str,
        items_json: &str,
        notes_json: &str,
    ) -> Result<BacklogRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let version: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM thread_backlogs WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await?;
        let record =
            insert_backlog(&mut tx, thread_id, version, items_json, notes_json, None).await?;
        tx.commit().await?;
        Ok(record)
    }

    /// Adds a confirmed correction and carries forward any open draft atomically.
    pub async fn save_backlog_correction(
        &self,
        thread_id: &str,
        confirmed: (&str, &str),
        draft: Option<(&str, &str)>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let version: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM thread_backlogs WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await?;
        insert_backlog(
            &mut tx,
            thread_id,
            version,
            confirmed.0,
            confirmed.1,
            Some(now_rfc3339()),
        )
        .await?;
        if let Some((items, notes)) = draft {
            insert_backlog(&mut tx, thread_id, version + 1, items, notes, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn latest_thread_backlog(
        &self,
        thread_id: &str,
    ) -> Result<Option<BacklogRecord>, StoreError> {
        Ok(sqlx::query_as::<_, BacklogRecord>(
            "SELECT thread_id, version, items_json, notes_json, approved_at, created_at
             FROM thread_backlogs WHERE thread_id = ? ORDER BY version DESC LIMIT 1",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn latest_confirmed_backlog(
        &self,
        thread_id: &str,
    ) -> Result<Option<BacklogRecord>, StoreError> {
        Ok(sqlx::query_as::<_, BacklogRecord>(
            "SELECT thread_id, version, items_json, notes_json, approved_at, created_at
             FROM thread_backlogs WHERE thread_id = ? AND approved_at IS NOT NULL
             ORDER BY version DESC LIMIT 1",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Every version, oldest first.
    pub async fn list_thread_backlogs(
        &self,
        thread_id: &str,
    ) -> Result<Vec<BacklogRecord>, StoreError> {
        Ok(sqlx::query_as::<_, BacklogRecord>(
            "SELECT thread_id, version, items_json, notes_json, approved_at, created_at
             FROM thread_backlogs WHERE thread_id = ? ORDER BY version ASC",
        )
        .bind(thread_id)
        .fetch_all(self.pool())
        .await?)
    }

    /// Records the tasks created from a version, and its approval once all exist.
    pub async fn record_thread_backlog_tasks(
        &self,
        thread_id: &str,
        version: i64,
        items_json: &str,
        approved: bool,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE thread_backlogs SET items_json = ?, approved_at = ?
             WHERE thread_id = ? AND version = ?",
        )
        .bind(items_json)
        .bind(approved.then(now_rfc3339))
        .bind(thread_id)
        .bind(version)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn workspace_max_task_criteria(
        &self,
        workspace_id: &str,
    ) -> Result<usize, StoreError> {
        let limit: i64 =
            sqlx::query_scalar("SELECT max_task_criteria FROM workspaces WHERE id = ?")
                .bind(workspace_id)
                .fetch_optional(self.pool())
                .await?
                .ok_or_else(|| StoreError::NotFound(format!("workspace {workspace_id}")))?;
        Ok(usize::try_from(limit.max(1)).unwrap_or(6))
    }

    /// The sessions with a confirmed backlog, for the scheduler.
    pub async fn threads_with_confirmed_backlog(&self) -> Result<Vec<String>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT thread_id FROM thread_backlogs WHERE approved_at IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn set_thread_integration_branch(
        &self,
        thread_id: &str,
        branch: &str,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE threads SET integration_branch = ? WHERE id = ?")
            .bind(branch)
            .bind(thread_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// The pull requests of the approval of exactly these commits, if there was one.
    pub async fn stage_delivery(
        &self,
        thread_id: &str,
        heads_json: &str,
    ) -> Result<Option<(String, String)>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT prs_json, approved_at FROM thread_stage_deliveries
             WHERE thread_id = ? AND heads_json = ?",
        )
        .bind(thread_id)
        .bind(heads_json)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn save_stage_delivery(
        &self,
        thread_id: &str,
        heads_json: &str,
        prs_json: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR REPLACE INTO thread_stage_deliveries
             (thread_id, heads_json, prs_json, approved_at) VALUES (?, ?, ?, ?)",
        )
        .bind(thread_id)
        .bind(heads_json)
        .bind(prs_json)
        .bind(now_rfc3339())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn integration_state(
        &self,
        thread_id: &str,
    ) -> Result<(Option<String>, Option<String>), StoreError> {
        Ok(sqlx::query_as(
            "SELECT verified_json, pending_json FROM thread_integration_state WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?
        .unwrap_or_default())
    }

    pub async fn begin_integration(
        &self,
        thread_id: &str,
        pending: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO thread_integration_state (thread_id, pending_json) VALUES (?, ?)
             ON CONFLICT (thread_id) DO UPDATE SET pending_json = excluded.pending_json",
        )
        .bind(thread_id)
        .bind(pending)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn finish_integration(
        &self,
        thread_id: &str,
        verified: Option<&str>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO thread_integration_state (thread_id, verified_json) VALUES (?, ?)
             ON CONFLICT (thread_id) DO UPDATE SET
                pending_json = NULL,
                verified_json = COALESCE(excluded.verified_json, thread_integration_state.verified_json)",
        )
        .bind(thread_id)
        .bind(verified)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn thread_integration_branch(
        &self,
        thread_id: &str,
    ) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar("SELECT integration_branch FROM threads WHERE id = ?")
            .bind(thread_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("thread {thread_id}")))
    }
}

async fn insert_backlog(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    thread_id: &str,
    version: i64,
    items_json: &str,
    notes_json: &str,
    approved_at: Option<String>,
) -> Result<BacklogRecord, StoreError> {
    let record = BacklogRecord {
        thread_id: thread_id.to_owned(),
        version,
        items_json: items_json.to_owned(),
        notes_json: notes_json.to_owned(),
        approved_at,
        created_at: now_rfc3339(),
    };
    sqlx::query(
        "INSERT INTO thread_backlogs
         (thread_id, version, items_json, notes_json, approved_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&record.thread_id)
    .bind(record.version)
    .bind(&record.items_json)
    .bind(&record.notes_json)
    .bind(&record.approved_at)
    .bind(&record.created_at)
    .execute(&mut **tx)
    .await?;
    Ok(record)
}
