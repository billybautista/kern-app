//! Persistence for F-12d: the tasks of a repository plan and their progress.
//!
//! Every status change is one transaction, like the per-repo turns.

use crate::db::{Store, now_rfc3339};
use crate::error::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureTaskStatus {
    Pending,
    Running,
    Done,
    Failed,
}

impl FeatureTaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Result<Self, StoreError> {
        match value {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            other => Err(StoreError::InvalidData(format!(
                "unknown task status: {other}"
            ))),
        }
    }
}

/// A task as the plan declares it, already in execution order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFeatureTask {
    pub task_id: String,
    pub title: String,
    pub size: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureTaskRecord {
    pub feature_id: String,
    pub repo_id: String,
    pub task_id: String,
    /// The Developer step that runs the task.
    pub step_id: String,
    pub position: u32,
    pub title: String,
    pub size: String,
    pub status: FeatureTaskStatus,
    pub summary: Option<String>,
    pub plan_key: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureTaskUpdate {
    Running,
    Done { summary: String },
    Failed { summary: String },
}

#[derive(Debug, sqlx::FromRow)]
struct TaskRow {
    feature_id: String,
    repo_id: String,
    task_id: String,
    step_id: String,
    position: i64,
    title: String,
    size: String,
    status: String,
    summary: Option<String>,
    plan_key: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

impl TryFrom<TaskRow> for FeatureTaskRecord {
    type Error = StoreError;

    fn try_from(row: TaskRow) -> Result<Self, StoreError> {
        Ok(Self {
            feature_id: row.feature_id,
            repo_id: row.repo_id,
            task_id: row.task_id,
            step_id: row.step_id,
            position: u32::try_from(row.position).map_err(|_| {
                StoreError::InvalidData(format!("invalid position {}", row.position))
            })?,
            title: row.title,
            size: row.size,
            status: FeatureTaskStatus::parse(&row.status)?,
            summary: row.summary,
            plan_key: row.plan_key,
            started_at: row.started_at,
            finished_at: row.finished_at,
        })
    }
}

macro_rules! select_tasks {
    ($tail:literal) => {
        concat!(
            "SELECT feature_id, repo_id, task_id, step_id, position, title, size, status, summary, \
             plan_key, started_at, finished_at FROM feature_tasks ",
            $tail
        )
    };
}

impl Store {
    /// Stores the tasks of one repository plan.
    ///
    /// The same plan keeps its progress; a different one replaces the rows.
    pub async fn sync_feature_tasks(
        &self,
        feature_id: &str,
        repo_id: &str,
        step_id: &str,
        plan_key: &str,
        tasks: &[NewFeatureTask],
    ) -> Result<Vec<FeatureTaskRecord>, StoreError> {
        let mut tx = self.begin_write().await?;
        let result = async {
            let current: Option<String> = sqlx::query_scalar(
                "SELECT plan_key FROM feature_tasks WHERE feature_id = ? AND repo_id = ? LIMIT 1",
            )
            .bind(feature_id)
            .bind(repo_id)
            .fetch_optional(&mut *tx)
            .await?;
            if current.as_deref() != Some(plan_key) {
                sqlx::query("DELETE FROM feature_tasks WHERE feature_id = ? AND repo_id = ?")
                    .bind(feature_id)
                    .bind(repo_id)
                    .execute(&mut *tx)
                    .await?;
                for (position, task) in tasks.iter().enumerate() {
                    sqlx::query(
                        "INSERT INTO feature_tasks (
                            feature_id, repo_id, task_id, step_id, position, title, size, status, plan_key
                         ) VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?)",
                    )
                    .bind(feature_id)
                    .bind(repo_id)
                    .bind(&task.task_id)
                    .bind(step_id)
                    .bind(i64::try_from(position).unwrap_or(i64::MAX))
                    .bind(&task.title)
                    .bind(&task.size)
                    .bind(plan_key)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            let rows = sqlx::query_as::<_, TaskRow>(select_tasks!(
                "WHERE feature_id = ? AND repo_id = ? ORDER BY position"
            ))
            .bind(feature_id)
            .bind(repo_id)
            .fetch_all(&mut *tx)
            .await?;
            rows.into_iter().map(FeatureTaskRecord::try_from).collect()
        }
        .await;
        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    /// Every task of the feature, repository by repository in execution order.
    pub async fn list_feature_tasks(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureTaskRecord>, StoreError> {
        let rows = sqlx::query_as::<_, TaskRow>(select_tasks!(
            "WHERE feature_id = ? ORDER BY repo_id, position"
        ))
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(FeatureTaskRecord::try_from).collect()
    }

    /// A finished task never changes again.
    pub async fn update_feature_task(
        &self,
        feature_id: &str,
        repo_id: &str,
        task_id: &str,
        update: FeatureTaskUpdate,
    ) -> Result<FeatureTaskRecord, StoreError> {
        let now = now_rfc3339();
        let mut tx = self.begin_write().await?;
        let result = async {
            let row = sqlx::query_as::<_, TaskRow>(select_tasks!(
                "WHERE feature_id = ? AND repo_id = ? AND task_id = ?"
            ))
            .bind(feature_id)
            .bind(repo_id)
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                StoreError::NotFound(format!("task {feature_id}/{repo_id}/{task_id}"))
            })?;
            let current = FeatureTaskRecord::try_from(row)?;
            if current.status == FeatureTaskStatus::Done {
                return Ok(current);
            }
            let (status, summary, started, finished) = match update {
                FeatureTaskUpdate::Running => (
                    FeatureTaskStatus::Running,
                    current.summary.clone(),
                    Some(current.started_at.clone().unwrap_or_else(|| now.clone())),
                    None,
                ),
                FeatureTaskUpdate::Done { summary } => (
                    FeatureTaskStatus::Done,
                    Some(summary),
                    Some(current.started_at.clone().unwrap_or_else(|| now.clone())),
                    Some(now.clone()),
                ),
                FeatureTaskUpdate::Failed { summary } => (
                    FeatureTaskStatus::Failed,
                    Some(summary),
                    Some(current.started_at.clone().unwrap_or_else(|| now.clone())),
                    Some(now.clone()),
                ),
            };
            sqlx::query(
                "UPDATE feature_tasks
                 SET status = ?, summary = ?, started_at = ?, finished_at = ?
                 WHERE feature_id = ? AND repo_id = ? AND task_id = ?",
            )
            .bind(status.as_str())
            .bind(&summary)
            .bind(&started)
            .bind(&finished)
            .bind(feature_id)
            .bind(repo_id)
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
            if status == FeatureTaskStatus::Done {
                // Progress: crashes in earlier tasks do not count against the next one.
                sqlx::query(
                    "UPDATE feature_step_repo_turns SET recoveries = 0
                     WHERE feature_id = ? AND step_id = ? AND repo_id = ?
                       AND status NOT IN ('done', 'failed')",
                )
                .bind(feature_id)
                .bind(&current.step_id)
                .bind(repo_id)
                .execute(&mut *tx)
                .await?;
            }
            Ok(FeatureTaskRecord {
                status,
                summary,
                started_at: started,
                finished_at: finished,
                ..current
            })
        }
        .await;
        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }
}
