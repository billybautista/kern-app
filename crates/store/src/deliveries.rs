//! Repository for `feature_deliveries` (migration 0003).

use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureDeliveryRecord {
    pub id: String,
    pub feature_id: String,
    pub repo_id: String,
    pub step_key: String,
    pub commit_message: Option<String>,
    pub pr_title: Option<String>,
    pub pr_body: Option<String>,
    pub commit_sha: Option<String>,
    pub pushed_sha: Option<String>,
    pub pr_number: Option<u64>,
    pub pr_url: Option<String>,
    pub stage: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpsertFeatureDelivery {
    pub feature_id: String,
    pub repo_id: String,
    pub step_key: String,
    pub commit_message: Option<String>,
    pub pr_title: Option<String>,
    pub pr_body: Option<String>,
    pub commit_sha: Option<String>,
    pub pushed_sha: Option<String>,
    pub pr_number: Option<u64>,
    pub pr_url: Option<String>,
    pub stage: String,
}

#[derive(Debug, FromRow)]
struct FeatureDeliveryRow {
    id: String,
    feature_id: String,
    repo_id: String,
    step_key: String,
    commit_message: Option<String>,
    pr_title: Option<String>,
    pr_body: Option<String>,
    commit_sha: Option<String>,
    pushed_sha: Option<String>,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    stage: String,
    updated_at: String,
}

impl TryFrom<FeatureDeliveryRow> for FeatureDeliveryRecord {
    type Error = StoreError;

    fn try_from(row: FeatureDeliveryRow) -> Result<Self, Self::Error> {
        let pr_number = match row.pr_number {
            Some(n) => Some(
                u64::try_from(n)
                    .map_err(|_| StoreError::InvalidData(format!("invalid pr_number: {n}")))?,
            ),
            None => None,
        };
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            repo_id: row.repo_id,
            step_key: row.step_key,
            commit_message: row.commit_message,
            pr_title: row.pr_title,
            pr_body: row.pr_body,
            commit_sha: row.commit_sha,
            pushed_sha: row.pushed_sha,
            pr_number,
            pr_url: row.pr_url,
            stage: row.stage,
            updated_at: row.updated_at,
        })
    }
}

impl Store {
    /// Idempotently inserts or updates a delivery record keyed by `(feature_id, repo_id, step_key)`.
    pub async fn upsert_feature_delivery(
        &self,
        input: UpsertFeatureDelivery,
    ) -> Result<FeatureDeliveryRecord, StoreError> {
        let now = now_rfc3339();
        let id = new_ulid();
        let pr_number_i64 = input
            .pr_number
            .map(i64::try_from)
            .transpose()
            .map_err(|_| StoreError::InvalidData("pr_number out of range".to_owned()))?;

        sqlx::query(
            "INSERT INTO feature_deliveries (
                id, feature_id, repo_id, step_key, commit_message, pr_title, pr_body,
                commit_sha, pushed_sha, pr_number, pr_url, stage, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, repo_id, step_key) DO UPDATE SET
                commit_message = COALESCE(excluded.commit_message, feature_deliveries.commit_message),
                pr_title = COALESCE(excluded.pr_title, feature_deliveries.pr_title),
                pr_body = COALESCE(excluded.pr_body, feature_deliveries.pr_body),
                commit_sha = COALESCE(excluded.commit_sha, feature_deliveries.commit_sha),
                pushed_sha = COALESCE(excluded.pushed_sha, feature_deliveries.pushed_sha),
                pr_number = COALESCE(excluded.pr_number, feature_deliveries.pr_number),
                pr_url = COALESCE(excluded.pr_url, feature_deliveries.pr_url),
                stage = excluded.stage,
                updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(&input.feature_id)
        .bind(&input.repo_id)
        .bind(&input.step_key)
        .bind(&input.commit_message)
        .bind(&input.pr_title)
        .bind(&input.pr_body)
        .bind(&input.commit_sha)
        .bind(&input.pushed_sha)
        .bind(pr_number_i64)
        .bind(&input.pr_url)
        .bind(&input.stage)
        .bind(&now)
        .execute(self.pool())
        .await?;

        self.get_feature_delivery(&input.feature_id, &input.repo_id, &input.step_key)
            .await?
            .ok_or_else(|| {
                StoreError::NotFound(format!(
                    "delivery {}/{}/{}",
                    input.feature_id, input.repo_id, input.step_key
                ))
            })
    }

    pub async fn get_feature_delivery(
        &self,
        feature_id: &str,
        repo_id: &str,
        step_key: &str,
    ) -> Result<Option<FeatureDeliveryRecord>, StoreError> {
        let row = sqlx::query_as::<_, FeatureDeliveryRow>(
            "SELECT id, feature_id, repo_id, step_key, commit_message, pr_title, pr_body,
                    commit_sha, pushed_sha, pr_number, pr_url, stage, updated_at
             FROM feature_deliveries
             WHERE feature_id = ? AND repo_id = ? AND step_key = ?",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(step_key)
        .fetch_optional(self.pool())
        .await?;

        row.map(FeatureDeliveryRecord::try_from).transpose()
    }

    /// Pull requests of completed features that are still open, as Kern last
    /// saw them: the ones that wait for the user's merge.
    pub async fn list_open_pr_deliveries(&self) -> Result<Vec<FeatureDeliveryRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureDeliveryRow>(
            "SELECT d.id, d.feature_id, d.repo_id, d.step_key, d.commit_message, d.pr_title,
                    d.pr_body, d.commit_sha, d.pushed_sha, d.pr_number, d.pr_url, d.stage,
                    d.updated_at
             FROM feature_deliveries d
             JOIN features f ON f.id = d.feature_id
             WHERE d.stage = 'pr_opened' AND d.pr_number IS NOT NULL
               AND f.status = 'completed'
             ORDER BY d.updated_at ASC, d.id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FeatureDeliveryRecord::try_from)
            .collect()
    }

    /// Moves one delivery to `stage` (merged, closed) without touching the rest.
    pub async fn set_delivery_stage(&self, id: &str, stage: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE feature_deliveries SET stage = ?, updated_at = ? WHERE id = ?")
            .bind(stage)
            .bind(now_rfc3339())
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn list_feature_deliveries(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureDeliveryRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureDeliveryRow>(
            "SELECT id, feature_id, repo_id, step_key, commit_message, pr_title, pr_body,
                    commit_sha, pushed_sha, pr_number, pr_url, stage, updated_at
             FROM feature_deliveries
             WHERE feature_id = ?
             ORDER BY updated_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;

        rows.into_iter()
            .map(FeatureDeliveryRecord::try_from)
            .collect()
    }
}
