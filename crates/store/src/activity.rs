//! Global feature activity used by notifications, the menu bar and close decisions.

use sqlx::FromRow;

use crate::db::Store;
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityFeatureRecord {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub readable_id: String,
    pub title: String,
    pub status: String,
    pub current_step: Option<String>,
    pub pending_tasks: u32,
    pub updated_at: String,
}

#[derive(Debug, FromRow)]
struct ActivityRow {
    id: String,
    workspace_id: String,
    workspace_name: String,
    readable_id: String,
    title: String,
    status: String,
    current_step: Option<String>,
    pending_tasks: i64,
    updated_at: String,
}

impl Store {
    /// Features that are running, waiting on the user, or still have a pending Human Task.
    pub async fn list_activity_features(&self) -> Result<Vec<ActivityFeatureRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ActivityRow>(
            "SELECT f.id, f.workspace_id, w.name AS workspace_name, f.readable_id, f.title,
                    f.status, f.current_step, f.updated_at,
                    (SELECT COUNT(*) FROM human_tasks ht
                      WHERE ht.feature_id = f.id AND ht.status = 'pending') AS pending_tasks
             FROM features f
             JOIN workspaces w ON w.id = f.workspace_id
             WHERE f.status = 'running'
                OR f.status = 'waiting_for_user'
                OR EXISTS (
                    SELECT 1 FROM human_tasks ht
                    WHERE ht.feature_id = f.id AND ht.status = 'pending'
                )
             ORDER BY f.updated_at DESC, f.id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|row| ActivityFeatureRecord {
                id: row.id,
                workspace_id: row.workspace_id,
                workspace_name: row.workspace_name,
                readable_id: row.readable_id,
                title: row.title,
                status: row.status,
                current_step: row.current_step,
                pending_tasks: u32::try_from(row.pending_tasks).unwrap_or(u32::MAX),
                updated_at: row.updated_at,
            })
            .collect())
    }
}
