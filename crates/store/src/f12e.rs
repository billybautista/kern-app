//! Persistence for F-12e: the model the user chose for a task, the failed
//! attempts of a task and the global engine settings.
//!
//! Every method is one transaction.

use sqlx::Row;

use crate::db::Store;
use crate::error::StoreError;
use crate::f12d::FeatureTaskStatus;

/// A provider and an optional model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskModelChoice {
    pub provider: String,
    pub model: Option<String>,
}

/// A choice together with the task and plan it was made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskModelChoiceRecord {
    pub repo_id: String,
    pub task_id: String,
    pub plan_key: String,
    pub choice: TaskModelChoice,
}

impl Store {
    /// Sets or clears the model of one task. A task that is done keeps its model.
    ///
    /// Returns the status of the task row when it exists for this plan. The row
    /// may not exist yet: the choice can be made when the plan is approved.
    pub async fn set_task_model_choice(
        &self,
        feature_id: &str,
        repo_id: &str,
        task_id: &str,
        plan_key: &str,
        choice: Option<&TaskModelChoice>,
    ) -> Result<Option<FeatureTaskStatus>, StoreError> {
        let mut tx = self.begin_write().await?;
        let result = async {
            let status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM feature_tasks
                 WHERE feature_id = ? AND repo_id = ? AND task_id = ? AND plan_key = ?",
            )
            .bind(feature_id)
            .bind(repo_id)
            .bind(task_id)
            .bind(plan_key)
            .fetch_optional(&mut *tx)
            .await?;
            if status.as_deref() == Some("done") {
                return Err(StoreError::InvalidState(format!(
                    "la task '{task_id}' ya terminó: no se le puede cambiar el modelo"
                )));
            }
            match choice {
                Some(choice) => {
                    sqlx::query(
                        "INSERT INTO feature_task_models
                             (feature_id, repo_id, task_id, plan_key, provider, model)
                         VALUES (?, ?, ?, ?, ?, ?)
                         ON CONFLICT (feature_id, repo_id, task_id) DO UPDATE SET
                             plan_key = excluded.plan_key,
                             provider = excluded.provider,
                             model = excluded.model",
                    )
                    .bind(feature_id)
                    .bind(repo_id)
                    .bind(task_id)
                    .bind(plan_key)
                    .bind(&choice.provider)
                    .bind(&choice.model)
                    .execute(&mut *tx)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "DELETE FROM feature_task_models
                         WHERE feature_id = ? AND repo_id = ? AND task_id = ?",
                    )
                    .bind(feature_id)
                    .bind(repo_id)
                    .bind(task_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            match status {
                Some(raw) => Ok(Some(match raw.as_str() {
                    "running" => FeatureTaskStatus::Running,
                    "failed" => FeatureTaskStatus::Failed,
                    _ => FeatureTaskStatus::Pending,
                })),
                None => Ok(None),
            }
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

    /// Every model the user chose for the feature, whatever the plan it was made for.
    pub async fn list_task_model_choices(
        &self,
        feature_id: &str,
    ) -> Result<Vec<TaskModelChoiceRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT repo_id, task_id, plan_key, provider, model
             FROM feature_task_models WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(TaskModelChoiceRecord {
                    repo_id: row.try_get("repo_id")?,
                    task_id: row.try_get("task_id")?,
                    plan_key: row.try_get("plan_key")?,
                    choice: TaskModelChoice {
                        provider: row.try_get("provider")?,
                        model: row.try_get("model")?,
                    },
                })
            })
            .collect()
    }

    /// Counts one more failed turn of the task and returns the new count.
    pub async fn record_task_failure(
        &self,
        feature_id: &str,
        repo_id: &str,
        task_id: &str,
    ) -> Result<u32, StoreError> {
        let attempts: Option<i64> = sqlx::query_scalar(
            "UPDATE feature_tasks SET attempts = attempts + 1
             WHERE feature_id = ? AND repo_id = ? AND task_id = ?
             RETURNING attempts",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?;
        let attempts = attempts.ok_or_else(|| {
            StoreError::NotFound(format!("task {feature_id}/{repo_id}/{task_id}"))
        })?;
        Ok(u32::try_from(attempts).unwrap_or(u32::MAX))
    }

    /// Marks that the next attempt of the task uses the size above.
    pub async fn mark_task_escalated(
        &self,
        feature_id: &str,
        repo_id: &str,
        task_id: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE feature_tasks SET escalated = 1
             WHERE feature_id = ? AND repo_id = ? AND task_id = ?",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(task_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_engine_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT value FROM engine_settings WHERE key = ?")
                .bind(key)
                .fetch_optional(self.pool())
                .await?,
        )
    }

    pub async fn set_engine_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO engine_settings (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn delete_engine_setting(&self, key: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM engine_settings WHERE key = ?")
            .bind(key)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}
