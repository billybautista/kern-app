//! Persistence for F-12f: review corrections and the fix tasks of findings.

use crate::db::Store;
use crate::error::StoreError;
use crate::f12d::NewFeatureTask;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewFixStatus {
    /// The correction turn started and has not been judged.
    Running,
    Applied,
    Discarded,
}

impl ReviewFixStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Applied => "applied",
            Self::Discarded => "discarded",
        }
    }
}

/// Identifies the correction of one repository in one run of a review step.
#[derive(Debug, Clone, Copy)]
pub struct ReviewFixRef<'a> {
    pub feature_id: &'a str,
    pub repo_id: &'a str,
    pub step_id: &'a str,
    pub cycle: u32,
    pub execution_key: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFixRecord {
    pub status: ReviewFixStatus,
    pub head_sha: String,
    pub tree: String,
    /// Findings the correction closed.
    pub fixed: Vec<String>,
    pub reason: Option<String>,
}

/// A finding to repair as its own task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFixTask {
    pub finding_id: String,
    pub task: NewFeatureTask,
}

impl Store {
    pub async fn put_review_fix(
        &self,
        key: ReviewFixRef<'_>,
        record: &ReviewFixRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO review_fixes (
                feature_id, repo_id, step_id, cycle, execution_key, status, head_sha, tree,
                fixed_json, reason
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, repo_id, step_id, cycle, execution_key) DO UPDATE SET
                status = excluded.status, head_sha = excluded.head_sha, tree = excluded.tree,
                fixed_json = excluded.fixed_json, reason = excluded.reason",
        )
        .bind(key.feature_id)
        .bind(key.repo_id)
        .bind(key.step_id)
        .bind(i64::from(key.cycle))
        .bind(key.execution_key)
        .bind(record.status.as_str())
        .bind(&record.head_sha)
        .bind(&record.tree)
        .bind(
            serde_json::to_string(&record.fixed)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?,
        )
        .bind(&record.reason)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_review_fix(
        &self,
        key: ReviewFixRef<'_>,
    ) -> Result<Option<ReviewFixRecord>, StoreError> {
        let row: Option<(String, String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT status, head_sha, tree, fixed_json, reason FROM review_fixes
             WHERE feature_id = ? AND repo_id = ? AND step_id = ? AND cycle = ?
               AND execution_key = ?",
        )
        .bind(key.feature_id)
        .bind(key.repo_id)
        .bind(key.step_id)
        .bind(i64::from(key.cycle))
        .bind(key.execution_key)
        .fetch_optional(self.pool())
        .await?;
        row.map(|(status, head_sha, tree, fixed, reason)| {
            let status = match status.as_str() {
                "running" => ReviewFixStatus::Running,
                "applied" => ReviewFixStatus::Applied,
                "discarded" => ReviewFixStatus::Discarded,
                other => {
                    return Err(StoreError::InvalidData(format!(
                        "unknown review fix status: {other}"
                    )));
                }
            };
            Ok(ReviewFixRecord {
                status,
                head_sha,
                tree,
                fixed: serde_json::from_str(&fixed)
                    .map_err(|err| StoreError::InvalidData(err.to_string()))?,
                reason,
            })
        })
        .transpose()
    }

    /// Forgets a correction that was undone before anyone judged it.
    pub async fn delete_review_fix(&self, key: ReviewFixRef<'_>) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM review_fixes
             WHERE feature_id = ? AND repo_id = ? AND step_id = ? AND cycle = ?
               AND execution_key = ?",
        )
        .bind(key.feature_id)
        .bind(key.repo_id)
        .bind(key.step_id)
        .bind(i64::from(key.cycle))
        .bind(key.execution_key)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Adds one task per finding after the ones the repository already has.
    /// Calling it again for the same run keeps the rows and their progress.
    /// Returns the tasks of `run_key`, in the order of `tasks`.
    pub async fn add_fix_tasks(
        &self,
        feature_id: &str,
        repo_id: &str,
        step_id: &str,
        run_key: &str,
        tasks: &[NewFixTask],
    ) -> Result<Vec<crate::f12d::FeatureTaskRecord>, StoreError> {
        let mut tx = self.begin_write().await?;
        let mut ids = Vec::with_capacity(tasks.len());
        let result: Result<(), StoreError> = async {
            for item in tasks {
                let existing: Option<String> = sqlx::query_scalar(
                    "SELECT task_id FROM feature_tasks
                     WHERE feature_id = ? AND repo_id = ? AND plan_key = ? AND finding_id = ?",
                )
                .bind(feature_id)
                .bind(repo_id)
                .bind(run_key)
                .bind(&item.finding_id)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some(id) = existing {
                    ids.push(id);
                    continue;
                }
                let position: i64 = sqlx::query_scalar(
                    "SELECT COALESCE(MAX(position) + 1, 0) FROM feature_tasks
                     WHERE feature_id = ? AND repo_id = ?",
                )
                .bind(feature_id)
                .bind(repo_id)
                .fetch_one(&mut *tx)
                .await?;
                // The position is unique in the repository, and so is the id.
                let id = format!("{}-{position}", item.task.task_id);
                sqlx::query(
                    "INSERT INTO feature_tasks (
                        feature_id, repo_id, task_id, step_id, position, title, size, status,
                        plan_key, finding_id
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
                )
                .bind(feature_id)
                .bind(repo_id)
                .bind(&id)
                .bind(step_id)
                .bind(position)
                .bind(&item.task.title)
                .bind(&item.task.size)
                .bind(run_key)
                .bind(&item.finding_id)
                .execute(&mut *tx)
                .await?;
                ids.push(id);
            }
            Ok(())
        }
        .await;
        if let Err(err) = result {
            let _ = tx.rollback().await;
            return Err(err);
        }
        tx.commit().await?;
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            rows.push(self.get_feature_task(feature_id, repo_id, &id).await?);
        }
        Ok(rows)
    }

    /// The plan key of a fix task, or `None` when the task is not one.
    pub async fn fix_task_run_key(
        &self,
        feature_id: &str,
        repo_id: &str,
        task_id: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT plan_key FROM feature_tasks
             WHERE feature_id = ? AND repo_id = ? AND task_id = ? AND finding_id IS NOT NULL",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?)
    }
}
