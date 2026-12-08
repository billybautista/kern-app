//! Persistence for F-14c: recovery of interrupted write turns and the resume of
//! any technical block. Each method is one transaction.

use kern_core::{FeatureCommand, Redactor, format_rfc3339_ms};

use crate::db::{Store, now_epoch_ms};
use crate::error::StoreError;
use crate::human_tasks::{HumanTaskRecord, cancel_human_task_tx};
use crate::models::Feature;
use crate::review_state::ExecutionCursorRecord;
use crate::transition::{apply_feature_command_tx, load_feature_tx};

/// What recovering a write turn decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnRecovery {
    /// The turn is `pending` again and marked as interrupted.
    Recovered { recoveries: u32 },
    /// The turn was recovered `limit` times already. Nothing changed.
    LimitReached { recoveries: u32 },
}

/// Identifies one repository turn of a step run.
#[derive(Debug, Clone, Copy)]
pub struct RepoTurnRef<'a> {
    pub feature_id: &'a str,
    pub step_id: &'a str,
    pub cycle: u32,
    pub execution_key: &'a str,
    pub repo_id: &'a str,
}

#[derive(Debug, Clone)]
pub struct BlockedResumeReceipt {
    pub feature: Feature,
    pub cancelled_tasks: Vec<HumanTaskRecord>,
}

/// Where the blocked feature runs again, when the block left a delivery
/// revision to redo.
#[derive(Debug, Clone, Default)]
pub struct BlockedResumePlan {
    pub restart_cursor: Option<ExecutionCursorRecord>,
}

impl Store {
    /// Makes an interrupted write turn runnable again.
    ///
    /// `counted` is true for a crash and false for a pause: only crashes count
    /// towards `limit`, so a turn that kills kernd each time cannot loop.
    pub async fn recover_repo_turn(
        &self,
        turn: RepoTurnRef<'_>,
        counted: bool,
        limit: u32,
    ) -> Result<TurnRecovery, StoreError> {
        let RepoTurnRef {
            feature_id,
            step_id,
            cycle,
            execution_key,
            repo_id,
        } = turn;
        let mut tx = self.begin_write().await?;
        let result = async {
            let current: Option<i64> = sqlx::query_scalar(
                "SELECT recoveries FROM feature_step_repo_turns
                 WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?
                   AND repo_id = ? AND status IN ('pending', 'running', 'uncertain')",
            )
            .bind(feature_id)
            .bind(step_id)
            .bind(i64::from(cycle))
            .bind(execution_key)
            .bind(repo_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(current) = current else {
                return Err(StoreError::NotFound(format!(
                    "recoverable repo turn {feature_id}/{step_id}/{cycle}/{repo_id}"
                )));
            };
            let current = u32::try_from(current).unwrap_or(u32::MAX);
            if counted && current >= limit {
                return Ok(TurnRecovery::LimitReached {
                    recoveries: current,
                });
            }
            let next = current.saturating_add(u32::from(counted));
            sqlx::query(
                "UPDATE feature_step_repo_turns
                 SET status = 'pending', recoveries = ?, interrupted = 1, finished_at = NULL
                 WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?
                   AND repo_id = ?",
            )
            .bind(i64::from(next))
            .bind(feature_id)
            .bind(step_id)
            .bind(i64::from(cycle))
            .bind(execution_key)
            .bind(repo_id)
            .execute(&mut *tx)
            .await?;
            Ok(TurnRecovery::Recovered { recoveries: next })
        }
        .await;
        finish(tx, result).await
    }

    /// A turn that runs again opens a new session, and agents number their
    /// requests from the start in each one. What the user approved or answered,
    /// and what a command returned, belongs to the earlier attempt: without this
    /// a new request with an old number would be approved without asking.
    ///
    /// A command left `running` keeps its number, so it is still reported as uncertain.
    pub async fn retire_attempt_answers(
        &self,
        feature_id: &str,
        step_id: &str,
        repo_id: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let result = async {
            sqlx::query(
                "UPDATE human_tasks SET logical_key = 'retired:' || id || ':' || logical_key
                 WHERE feature_id = ? AND step = ? AND status = 'resolved'
                   AND kind IN ('permission', 'question')
                   AND (logical_key LIKE 'permission:%' OR logical_key LIKE 'question:%'
                        OR (logical_key LIKE 'delegated-v2:%'
                            AND COALESCE(json_extract(response_json, '$.selected_option'), '')
                                NOT IN ('deny', 'reject')))",
            )
            .bind(feature_id)
            .bind(step_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE feature_delegated_commands
                 SET request_id = 'retired:' || id || ':' || request_id
                 WHERE feature_id = ? AND step_id = ? AND repo_id = ? AND status = 'executed'
                   AND request_id NOT LIKE 'retired:%'",
            )
            .bind(feature_id)
            .bind(step_id)
            .bind(repo_id)
            .execute(&mut *tx)
            .await?;
            Ok(())
        }
        .await;
        finish(tx, result).await
    }

    /// `feature.resume` on a blocked feature, whatever the cause.
    ///
    /// Cancels the pending technical tasks, forgets the state a block would
    /// replay without looking again (failed turns of the blocked step, the
    /// recovery counters, denied permissions) and unblocks.
    pub async fn resume_blocked_feature(
        &self,
        feature_id: &str,
        plan: BlockedResumePlan,
        redactor: Option<&Redactor>,
    ) -> Result<BlockedResumeReceipt, StoreError> {
        let now_ms = now_epoch_ms();
        let now =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let result = async {
            let feature = load_feature_tx(&mut tx, feature_id).await?;
            if feature.status != "blocked" {
                return Err(StoreError::InvalidState(format!(
                    "solo se puede reanudar un bloqueo desde 'blocked'; el estado actual es '{}'",
                    feature.status
                )));
            }
            let pending: Vec<(String, String)> = sqlx::query_as(
                "SELECT id, step FROM human_tasks
                 WHERE feature_id = ? AND kind = 'technical_block' AND status = 'pending'
                 ORDER BY created_at ASC, id ASC",
            )
            .bind(feature_id)
            .fetch_all(&mut *tx)
            .await?;
            let mut cancelled_tasks = Vec::new();
            for (task_id, _) in &pending {
                cancelled_tasks.push(
                    cancel_human_task_tx(&mut tx, task_id, &now, redactor)
                        .await?
                        .task,
                );
            }
            for (_, step) in &pending {
                reset_failed_turns(&mut tx, feature_id, step).await?;
            }
            sqlx::query(
                "UPDATE feature_step_repo_turns SET recoveries = 0
                 WHERE feature_id = ? AND status NOT IN ('done', 'failed')",
            )
            .bind(feature_id)
            .execute(&mut *tx)
            .await?;
            forget_denied_permissions(&mut tx, feature_id).await?;
            if let Some(cursor) = &plan.restart_cursor {
                restart_cursor(&mut tx, cursor).await?;
            }
            let receipt = apply_feature_command_tx(
                &mut tx,
                feature_id,
                FeatureCommand::Unblock,
                now_ms,
                redactor,
                #[cfg(test)]
                None,
            )
            .await?;
            Ok(BlockedResumeReceipt {
                feature: receipt.feature,
                cancelled_tasks,
            })
        }
        .await;
        finish(tx, result).await
    }
}

/// A failed turn replays its failure from the database, so a block caused by
/// it would block again without running anything.
async fn reset_failed_turns(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE feature_step_repo_turns
         SET status = 'pending', output_json = NULL, findings_json = NULL,
             started_at = NULL, finished_at = NULL
         WHERE feature_id = ? AND step_id = ? AND status = 'failed'
           AND cycle = (SELECT MAX(cycle) FROM feature_step_repo_turns
                        WHERE feature_id = ? AND step_id = ?)",
    )
    .bind(feature_id)
    .bind(step_id)
    .bind(feature_id)
    .bind(step_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A denied setup or service permission is replayed by its key. Freeing the
/// key makes the engine ask again.
async fn forget_denied_permissions(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE human_tasks
         SET logical_key = logical_key || ':denied:' || id
         WHERE feature_id = ? AND kind = 'permission' AND status = 'resolved'
           AND (logical_key LIKE 'service:%' OR logical_key LIKE 'setup-permission:%')
           AND json_extract(response_json, '$.selected_option') IN ('deny', 'reject')",
    )
    .bind(feature_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM feature_service_permissions WHERE feature_id = ? AND status = 'denied'",
    )
    .bind(feature_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn restart_cursor(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    cursor: &ExecutionCursorRecord,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE feature_execution_cursors
         SET execution_key = ?, resume_step_index = ?, status = 'active', updated_at = ?
         WHERE feature_id = ?",
    )
    .bind(&cursor.execution_key)
    .bind(cursor.resume_step_index)
    .bind(
        format_rfc3339_ms(now_epoch_ms())
            .map_err(|err| StoreError::InvalidData(err.to_string()))?,
    )
    .bind(&cursor.feature_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn finish<T>(
    tx: sqlx::Transaction<'_, sqlx::Sqlite>,
    result: Result<T, StoreError>,
) -> Result<T, StoreError> {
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
