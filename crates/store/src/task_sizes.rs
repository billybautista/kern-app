//! Size of a loose task and the reviews of its brief with its plan (migration 0024).

use sqlx::FromRow;

use crate::db::{Store, now_rfc3339};
use crate::engine_recovery::reset_step_tx;
use crate::error::StoreError;
use crate::features::append_feature_event_tx;
use crate::models::FeatureEvent;

#[derive(Debug, Clone, Default, PartialEq, Eq, FromRow)]
pub struct TaskSizeRecord {
    pub chosen_size: Option<String>,
    /// Backlog version of the session when the user asked to split the task.
    pub split_after_version: Option<i64>,
}

/// One brief and plan pair the user was asked to approve.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct PlanReviewRecord {
    pub revision: i64,
    pub brief_version: i64,
    pub comment_count: i64,
    pub plan_json: String,
}

impl Store {
    pub async fn task_size(&self, feature_id: &str) -> Result<TaskSizeRecord, StoreError> {
        Ok(sqlx::query_as::<_, TaskSizeRecord>(
            "SELECT chosen_size, split_after_version FROM feature_sizes WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?
        .unwrap_or_default())
    }

    pub async fn choose_task_size(&self, feature_id: &str, size: &str) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_sizes (feature_id, chosen_size) VALUES (?, ?)
             ON CONFLICT(feature_id) DO UPDATE SET chosen_size = excluded.chosen_size",
        )
        .bind(feature_id)
        .bind(size)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn request_task_split(
        &self,
        feature_id: &str,
        backlog_version: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_sizes (feature_id, split_after_version) VALUES (?, ?)
             ON CONFLICT(feature_id)
             DO UPDATE SET split_after_version = excluded.split_after_version",
        )
        .bind(feature_id)
        .bind(backlog_version)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Records that a small task became normal, with its event, once per brief
    /// version. `None` means that version was already recorded.
    pub async fn record_size_promotion(
        &self,
        feature_id: &str,
        brief_version: u32,
        reasons_json: &str,
        payload_json: &str,
    ) -> Result<Option<FeatureEvent>, StoreError> {
        let now = now_rfc3339();
        let mut tx = self.begin_write().await?;
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO feature_size_promotions
                (feature_id, brief_version, reasons_json, created_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(feature_id)
        .bind(i64::from(brief_version))
        .bind(reasons_json)
        .bind(&now)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Ok(None);
        }
        let event = append_feature_event_tx(
            &mut tx,
            feature_id,
            "task_size_promoted",
            payload_json,
            &now,
        )
        .await?;
        tx.commit().await?;
        Ok(Some(event))
    }

    pub async fn latest_plan_review(
        &self,
        feature_id: &str,
    ) -> Result<Option<PlanReviewRecord>, StoreError> {
        Ok(sqlx::query_as::<_, PlanReviewRecord>(
            "SELECT revision, brief_version, comment_count, plan_json FROM feature_plan_reviews
             WHERE feature_id = ? ORDER BY revision DESC LIMIT 1",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn add_plan_review(
        &self,
        feature_id: &str,
        review: &PlanReviewRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR IGNORE INTO feature_plan_reviews
                (feature_id, revision, brief_version, comment_count, plan_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(feature_id)
        .bind(review.revision)
        .bind(review.brief_version)
        .bind(review.comment_count)
        .bind(&review.plan_json)
        .bind(now_rfc3339())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Keeps the change asked on the plan and puts its planners back to run, in one
    /// transaction: a crash cannot replan without the change. Once per decision.
    pub async fn request_plan_change(
        &self,
        feature_id: &str,
        task_id: &str,
        text: &str,
        planners: &[(String, u32)],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO feature_plan_comments (task_id, feature_id, text, created_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(task_id)
        .bind(feature_id)
        .bind(text)
        .bind(now_rfc3339())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted > 0 {
            for (step_id, cycle) in planners {
                reset_step_tx(&mut tx, feature_id, step_id, *cycle, "").await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn plan_comments(&self, feature_id: &str) -> Result<Vec<String>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT text FROM feature_plan_comments WHERE feature_id = ? ORDER BY rowid",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?)
    }
}
