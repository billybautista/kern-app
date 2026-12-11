//! Dependencies of a plan's task that the user chose not to wait for.

use kern_core::format_rfc3339_ms;

use crate::db::{Store, now_epoch_ms};
use crate::error::StoreError;

impl Store {
    /// Records that `feature_id` no longer waits for the tasks with `keys`.
    pub async fn skip_plan_dependencies(
        &self,
        feature_id: &str,
        keys: &[String],
    ) -> Result<(), StoreError> {
        let now = format_rfc3339_ms(now_epoch_ms())
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        for key in keys {
            sqlx::query(
                "INSERT OR IGNORE INTO plan_dependency_skips (feature_id, dependency_key, created_at)
                 VALUES (?, ?, ?)",
            )
            .bind(feature_id)
            .bind(key)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The dependency keys `feature_id` no longer waits for.
    pub async fn skipped_plan_dependencies(
        &self,
        feature_id: &str,
    ) -> Result<Vec<String>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT dependency_key FROM plan_dependency_skips
             WHERE feature_id = ? ORDER BY dependency_key",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?)
    }
}
