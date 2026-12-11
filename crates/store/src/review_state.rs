//! Findings, repair attempts, delivery checklist and local performance.
//!
//! `agent_performance` is write-only for the workflow. Reports may read it.
//! It has no columns for prompts, source code or secrets.

use kern_core::{FeatureCommand, HumanTaskResponse, Redactor};
use sqlx::{Sqlite, Transaction};

use crate::db::{Store, new_ulid, now_epoch_ms, now_rfc3339};
use crate::error::StoreError;
use crate::human_tasks::{RespondHumanTaskReceipt, respond_human_task_tx};
use crate::transition::{DomainTransitionReceipt, apply_feature_command_tx, load_feature_tx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingRecord {
    pub feature_id: String,
    pub finding_id: String,
    pub repo_id: String,
    pub file_path: String,
    pub category: String,
    pub title_normalized: String,
    pub human_resolution: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingObservationRecord {
    pub id: String,
    pub feature_id: String,
    pub finding_id: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub severity: String,
    pub line: u32,
    pub title: String,
    pub detail: String,
    pub recommendation: String,
    pub blocking: bool,
    pub status: String,
    pub decision: Option<String>,
    pub decision_reason: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingResponseRecord {
    pub id: String,
    pub feature_id: String,
    pub finding_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub status: String,
    pub description: String,
    pub reproduction_test: Option<String>,
    pub reproduction_result: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepairAttemptRecord {
    pub id: String,
    pub feature_id: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub stage: String,
    pub agent_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub status: String,
    pub findings_json: String,
    pub summary: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRevisionRecord {
    pub feature_id: String,
    pub revision: u32,
    pub status: String,
    pub reason: Option<String>,
    pub waiver_reason: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecklistItemRecord {
    pub id: String,
    pub feature_id: String,
    pub revision: u32,
    pub criterion_id: String,
    pub repo_id: Option<String>,
    pub steps_json: String,
    pub expected_result: String,
    pub reason: Option<String>,
    pub status: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrReconciliationRecord {
    pub feature_id: String,
    pub revision: u32,
    pub repo_id: String,
    pub pr_number: u64,
    pub action: String,
    pub status: String,
    pub notice_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionCursorRecord {
    pub feature_id: String,
    pub execution_key: String,
    pub revision: u32,
    pub resume_step_index: i64,
    pub end_step_index: i64,
    pub visible_cycle: u32,
    pub kind: String,
    pub agent_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceRecord {
    pub id: String,
    pub feature_id: String,
    pub execution_key: String,
    pub run_key: String,
    pub step_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub role: String,
    pub repo_id: Option<String>,
    /// Set when the row is the work of one task.
    pub task_id: Option<String>,
    pub change_kind: Option<String>,
    pub verification_first_attempt: Option<i64>,
    pub review_first_attempt: Option<i64>,
    pub cycles: u32,
    pub execution_ms: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct NewPerformance {
    pub feature_id: String,
    pub execution_key: String,
    pub run_key: String,
    pub step_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub role: String,
    pub repo_id: Option<String>,
    pub task_id: Option<String>,
    pub change_kind: Option<String>,
    pub cycles: u32,
    pub execution_ms: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
}

fn u32_from(value: i64, label: &str) -> Result<u32, StoreError> {
    u32::try_from(value).map_err(|_| StoreError::InvalidData(format!("invalid {label}: {value}")))
}

async fn put_execution_cursor_tx(
    tx: &mut Transaction<'_, Sqlite>,
    cursor: &ExecutionCursorRecord,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO feature_execution_cursors (
                feature_id, execution_key, revision, resume_step_index, end_step_index,
                visible_cycle, kind, agent_id, status, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id) DO UPDATE SET
                execution_key = excluded.execution_key,
                revision = excluded.revision,
                resume_step_index = excluded.resume_step_index,
                end_step_index = excluded.end_step_index,
                visible_cycle = excluded.visible_cycle,
                kind = excluded.kind,
                agent_id = excluded.agent_id,
                status = excluded.status,
                updated_at = excluded.updated_at",
    )
    .bind(&cursor.feature_id)
    .bind(&cursor.execution_key)
    .bind(i64::from(cursor.revision))
    .bind(cursor.resume_step_index)
    .bind(cursor.end_step_index)
    .bind(i64::from(cursor.visible_cycle))
    .bind(&cursor.kind)
    .bind(&cursor.agent_id)
    .bind(&cursor.status)
    .bind(now_rfc3339())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn manual_decision_task(
    tx: &mut Transaction<'_, Sqlite>,
    feature_id: &str,
    revision: u32,
    can_continue_confirmation: bool,
) -> Result<String, StoreError> {
    let task_id = sqlx::query_scalar(
        "SELECT tasks.id FROM human_tasks tasks
         JOIN features ON features.id = tasks.feature_id
         JOIN feature_delivery_revisions delivery ON delivery.feature_id = features.id
         WHERE features.id = ? AND features.status = 'waiting_for_user'
           AND delivery.revision = ? AND delivery.status = 'active'
           AND (delivery.confirmation_pending = 0 OR ?)
           AND delivery.revision = (SELECT MAX(revision) FROM feature_delivery_revisions WHERE feature_id = features.id)
           AND NOT EXISTS (SELECT 1 FROM feature_execution_cursors cursor
                 WHERE cursor.feature_id = features.id AND cursor.status = 'active'
                   AND (cursor.kind != 'delivery_revision' OR cursor.revision != delivery.revision))
           AND tasks.logical_key = ? AND tasks.kind = 'manual_verification' AND tasks.status = 'pending'",
    )
    .bind(feature_id)
    .bind(i64::from(revision))
    .bind(can_continue_confirmation)
    .bind(format!("manual:{revision}"))
    .fetch_optional(&mut **tx)
    .await?;
    task_id.ok_or_else(|| {
        StoreError::InvalidState("La revisión no admite esta decisión de entrega.".to_owned())
    })
}

async fn resolve_delivery_task(
    tx: &mut Transaction<'_, Sqlite>,
    task_id: &str,
    option: &str,
    text: Option<&str>,
    redactor: &Redactor,
) -> Result<RespondHumanTaskReceipt, StoreError> {
    respond_human_task_tx(
        tx,
        task_id,
        HumanTaskResponse {
            selected_option: Some(option.to_owned()),
            text: text.map(str::to_owned),
            data: None,
        },
        &now_rfc3339(),
        Some(redactor),
    )
    .await
}

async fn queue_delivery_revision_tx(
    tx: &mut Transaction<'_, Sqlite>,
    cursor: &ExecutionCursorRecord,
    reason: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE feature_delivery_revisions SET status = 'superseded'
         WHERE feature_id = ? AND revision < ? AND status = 'active'",
    )
    .bind(&cursor.feature_id)
    .bind(i64::from(cursor.revision))
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO feature_delivery_revisions (feature_id, revision, status, reason, created_at)
         VALUES (?, ?, 'active', ?, ?)",
    )
    .bind(&cursor.feature_id)
    .bind(i64::from(cursor.revision))
    .bind(reason)
    .bind(now_rfc3339())
    .execute(&mut **tx)
    .await?;
    put_execution_cursor_tx(tx, cursor).await
}

const FINALIZABLE_MANUAL_CONFIRMATION: &str = "SELECT delivery.revision, tasks.id
             FROM feature_delivery_revisions delivery
             JOIN features ON features.id = delivery.feature_id
             JOIN human_tasks tasks ON tasks.feature_id = delivery.feature_id
             WHERE delivery.feature_id = ? AND features.status = 'waiting_for_user'
               AND delivery.revision = (SELECT MAX(revision) FROM feature_delivery_revisions WHERE feature_id = delivery.feature_id)
               AND ((delivery.status = 'active' AND delivery.confirmation_pending = 1)
                    OR delivery.status = 'confirmed')
               AND tasks.logical_key = 'manual:' || delivery.revision
               AND tasks.kind = 'manual_verification' AND tasks.status = 'pending'
               AND NOT EXISTS (SELECT 1 FROM feature_pr_reconciliations pr
                   WHERE pr.feature_id = delivery.feature_id AND pr.revision = delivery.revision
                     AND pr.status = 'pending')";

impl Store {
    pub async fn upsert_finding(&self, finding: &FindingRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_findings (
                feature_id, finding_id, repo_id, file_path, category, title_normalized, human_resolution
             ) VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, finding_id) DO UPDATE SET
                human_resolution = COALESCE(excluded.human_resolution, feature_findings.human_resolution)",
        )
        .bind(&finding.feature_id)
        .bind(&finding.finding_id)
        .bind(&finding.repo_id)
        .bind(&finding.file_path)
        .bind(&finding.category)
        .bind(&finding.title_normalized)
        .bind(&finding.human_resolution)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn set_finding_resolution(
        &self,
        feature_id: &str,
        finding_id: &str,
        resolution: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE feature_findings SET human_resolution = ? WHERE feature_id = ? AND finding_id = ?",
        )
        .bind(resolution)
        .bind(feature_id)
        .bind(finding_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_findings(&self, feature_id: &str) -> Result<Vec<FindingRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FindingRow>(
            "SELECT feature_id, finding_id, repo_id, file_path, category, title_normalized, human_resolution
             FROM feature_findings WHERE feature_id = ? ORDER BY finding_id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(FindingRecord::from).collect())
    }

    pub async fn upsert_observation(
        &self,
        observation: &FindingObservationRecord,
    ) -> Result<(), StoreError> {
        let id = if observation.id.is_empty() {
            new_ulid()
        } else {
            observation.id.clone()
        };
        sqlx::query(
            "INSERT INTO feature_finding_observations (
                id, feature_id, finding_id, repo_id, step_id, cycle, execution_key, severity, line,
                title, detail, recommendation, blocking, status, decision, decision_reason, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, finding_id, step_id, cycle, execution_key) DO UPDATE SET
                severity = excluded.severity,
                line = excluded.line,
                title = excluded.title,
                detail = excluded.detail,
                recommendation = excluded.recommendation,
                blocking = excluded.blocking,
                status = excluded.status,
                decision = excluded.decision,
                decision_reason = excluded.decision_reason",
        )
        .bind(&id)
        .bind(&observation.feature_id)
        .bind(&observation.finding_id)
        .bind(&observation.repo_id)
        .bind(&observation.step_id)
        .bind(i64::from(observation.cycle))
        .bind(&observation.execution_key)
        .bind(&observation.severity)
        .bind(i64::from(observation.line))
        .bind(&observation.title)
        .bind(&observation.detail)
        .bind(&observation.recommendation)
        .bind(i64::from(observation.blocking))
        .bind(&observation.status)
        .bind(&observation.decision)
        .bind(&observation.decision_reason)
        .bind(&observation.created_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_observations(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FindingObservationRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ObservationRow>(
            "SELECT id, feature_id, finding_id, repo_id, step_id, cycle, execution_key, severity, line,
                    title, detail, recommendation, blocking, status, decision, decision_reason, created_at
             FROM feature_finding_observations
             WHERE feature_id = ?
             ORDER BY cycle ASC, created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FindingObservationRecord::try_from)
            .collect()
    }

    pub async fn upsert_finding_response(
        &self,
        response: &FindingResponseRecord,
    ) -> Result<(), StoreError> {
        let id = if response.id.is_empty() {
            new_ulid()
        } else {
            response.id.clone()
        };
        sqlx::query(
            "INSERT INTO feature_finding_responses (
                id, feature_id, finding_id, cycle, execution_key, status, description,
                reproduction_test, reproduction_result, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, finding_id, cycle, execution_key) DO UPDATE SET
                status = excluded.status,
                description = excluded.description,
                reproduction_test = excluded.reproduction_test,
                reproduction_result = excluded.reproduction_result",
        )
        .bind(&id)
        .bind(&response.feature_id)
        .bind(&response.finding_id)
        .bind(i64::from(response.cycle))
        .bind(&response.execution_key)
        .bind(&response.status)
        .bind(&response.description)
        .bind(&response.reproduction_test)
        .bind(&response.reproduction_result)
        .bind(&response.created_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_finding_responses(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FindingResponseRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ResponseRow>(
            "SELECT id, feature_id, finding_id, cycle, execution_key, status, description,
                    reproduction_test, reproduction_result, created_at
             FROM feature_finding_responses
             WHERE feature_id = ?
             ORDER BY cycle ASC, created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FindingResponseRecord::try_from)
            .collect()
    }

    pub async fn upsert_repair_attempt(
        &self,
        attempt: &RepairAttemptRecord,
    ) -> Result<(), StoreError> {
        let id = if attempt.id.is_empty() {
            new_ulid()
        } else {
            attempt.id.clone()
        };
        sqlx::query(
            "INSERT INTO feature_repair_attempts (
                id, feature_id, repo_id, step_id, cycle, execution_key, stage, agent_id, provider,
                model, status, findings_json, summary, started_at, finished_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, execution_key) DO UPDATE SET
                status = excluded.status,
                summary = excluded.summary,
                findings_json = excluded.findings_json,
                finished_at = COALESCE(excluded.finished_at, feature_repair_attempts.finished_at)",
        )
        .bind(&id)
        .bind(&attempt.feature_id)
        .bind(&attempt.repo_id)
        .bind(&attempt.step_id)
        .bind(i64::from(attempt.cycle))
        .bind(&attempt.execution_key)
        .bind(&attempt.stage)
        .bind(&attempt.agent_id)
        .bind(&attempt.provider)
        .bind(&attempt.model)
        .bind(&attempt.status)
        .bind(&attempt.findings_json)
        .bind(&attempt.summary)
        .bind(&attempt.started_at)
        .bind(&attempt.finished_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_repair_attempts(
        &self,
        feature_id: &str,
    ) -> Result<Vec<RepairAttemptRecord>, StoreError> {
        let rows = sqlx::query_as::<_, AttemptRow>(
            "SELECT id, feature_id, repo_id, step_id, cycle, execution_key, stage, agent_id, provider,
                    model, status, findings_json, summary, started_at, finished_at
             FROM feature_repair_attempts
             WHERE feature_id = ?
             ORDER BY cycle ASC, started_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(RepairAttemptRecord::try_from)
            .collect()
    }

    pub async fn put_execution_cursor(
        &self,
        cursor: &ExecutionCursorRecord,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        put_execution_cursor_tx(&mut tx, cursor).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_execution_cursor(
        &self,
        feature_id: &str,
    ) -> Result<Option<ExecutionCursorRecord>, StoreError> {
        let row = sqlx::query_as::<_, CursorRow>(
            "SELECT feature_id, execution_key, revision, resume_step_index, end_step_index,
                    visible_cycle, kind, agent_id, status
             FROM feature_execution_cursors WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(ExecutionCursorRecord::try_from).transpose()
    }

    pub async fn clear_execution_cursor(&self, feature_id: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM feature_execution_cursors WHERE feature_id = ?")
            .bind(feature_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Persists the user's confirmation and every PR edit before contacting GitHub.
    pub async fn begin_manual_confirmation(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        manual_decision_task(&mut tx, feature_id, revision, true).await?;
        sqlx::query(
            "UPDATE feature_delivery_revisions SET confirmation_pending = 1
             WHERE feature_id = ? AND revision = ?",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO feature_pr_reconciliations
                (feature_id, revision, repo_id, pr_number, action, status, updated_at)
             SELECT feature_id, revision, repo_id, pr_number, 'clear_notice', 'pending', ?
             FROM feature_delivery_revision_prs WHERE feature_id = ? AND revision = ?",
        )
        .bind(now_rfc3339())
        .bind(feature_id)
        .bind(i64::from(revision))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn manual_confirmation_ready(&self, feature_id: &str) -> Result<bool, StoreError> {
        let decision: Option<(i64, String)> = sqlx::query_as(FINALIZABLE_MANUAL_CONFIRMATION)
            .bind(feature_id)
            .fetch_optional(self.pool())
            .await?;
        Ok(decision.is_some())
    }

    /// Finalizes a durable confirmation once the last PR edit has been checkpointed.
    pub async fn finish_manual_confirmation(
        &self,
        feature_id: &str,
        redactor: &Redactor,
    ) -> Result<Option<RespondHumanTaskReceipt>, StoreError> {
        let mut tx = self.begin_write().await?;
        let decision: Option<(i64, String)> = sqlx::query_as(FINALIZABLE_MANUAL_CONFIRMATION)
            .bind(feature_id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((revision, task_id)) = decision else {
            return Ok(None);
        };
        sqlx::query(
            "UPDATE feature_checklist_items SET status = 'confirmed'
             WHERE feature_id = ? AND revision = ? AND status = 'pending'",
        )
        .bind(feature_id)
        .bind(revision)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE feature_delivery_revisions SET status = 'confirmed', confirmation_pending = 0
             WHERE feature_id = ? AND revision = ?",
        )
        .bind(feature_id)
        .bind(revision)
        .execute(&mut *tx)
        .await?;
        let receipt = resolve_delivery_task(&mut tx, &task_id, "confirm", None, redactor).await?;
        tx.commit().await?;
        Ok(Some(receipt))
    }

    pub async fn waive_manual_delivery(
        &self,
        feature_id: &str,
        revision: u32,
        reason: &str,
        redactor: &Redactor,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        let task_id = manual_decision_task(&mut tx, feature_id, revision, false).await?;
        let has_pr: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM feature_delivery_revision_prs WHERE feature_id = ? AND revision = ?)",
        ).bind(feature_id).bind(i64::from(revision)).fetch_one(&mut *tx).await?;
        if !has_pr {
            return Err(StoreError::InvalidState(
                "la dispensa requiere pull requests entregados".to_owned(),
            ));
        }
        let has_other_task: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM human_tasks WHERE feature_id = ? AND id != ? AND status = 'pending' AND blocking = 1)",
        ).bind(feature_id).bind(&task_id).fetch_one(&mut *tx).await?;
        if has_other_task {
            return Err(StoreError::InvalidState(
                "hay otras puertas humanas pendientes antes de completar con dispensa".to_owned(),
            ));
        }
        let reason = redactor.redact(reason);
        sqlx::query(
            "UPDATE feature_checklist_items SET status = 'waived', detail = ?
             WHERE feature_id = ? AND revision = ? AND status = 'pending'",
        )
        .bind(&reason)
        .bind(feature_id)
        .bind(i64::from(revision))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE feature_delivery_revisions SET status = 'waived', waiver_reason = ?
             WHERE feature_id = ? AND revision = ?",
        )
        .bind(&reason)
        .bind(feature_id)
        .bind(i64::from(revision))
        .execute(&mut *tx)
        .await?;
        let receipt =
            resolve_delivery_task(&mut tx, &task_id, "waive", Some(&reason), redactor).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn revise_manual_delivery(
        &self,
        cursor: &ExecutionCursorRecord,
        revision: u32,
        description: &str,
        rejection: Option<(&str, &str)>,
        redactor: &Redactor,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        let task_id = manual_decision_task(&mut tx, &cursor.feature_id, revision, false).await?;
        let (option, response) = if let Some((criterion, reason)) = rejection {
            let updated = sqlx::query(
                "UPDATE feature_checklist_items SET status = 'rejected', detail = ?
                 WHERE feature_id = ? AND revision = ? AND criterion_id = ?",
            )
            .bind(redactor.redact(reason))
            .bind(&cursor.feature_id)
            .bind(i64::from(revision))
            .bind(criterion)
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(StoreError::NotFound(format!(
                    "criterio '{criterion}' no encontrado en la revisión {revision}"
                )));
            }
            ("reject", reason)
        } else {
            ("change", description)
        };
        queue_delivery_revision_tx(&mut tx, cursor, &redactor.redact(description)).await?;
        let receipt =
            resolve_delivery_task(&mut tx, &task_id, option, Some(response), redactor).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn reopen_delivery(
        &self,
        cursor: &ExecutionCursorRecord,
        revision: u32,
        step: String,
        reason: &str,
        redactor: &Redactor,
    ) -> Result<DomainTransitionReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        let feature = load_feature_tx(&mut tx, &cursor.feature_id).await?;
        let latest: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(revision) FROM feature_delivery_revisions WHERE feature_id = ?",
        )
        .bind(&cursor.feature_id)
        .fetch_one(&mut *tx)
        .await?;
        if feature.status != "completed" || latest != Some(i64::from(revision)) {
            return Err(StoreError::InvalidState(
                "la feature no está completada o la revisión está desactualizada".to_owned(),
            ));
        }
        let reason = redactor.redact(reason);
        queue_delivery_revision_tx(&mut tx, cursor, &reason).await?;
        sqlx::query("INSERT INTO feature_delivery_reopens (feature_id, revision) VALUES (?, ?)")
            .bind(&cursor.feature_id)
            .bind(i64::from(cursor.revision))
            .execute(&mut *tx)
            .await?;
        let receipt = apply_feature_command_tx(
            &mut tx,
            &cursor.feature_id,
            FeatureCommand::Reopen { step, reason },
            now_epoch_ms(),
            Some(redactor),
            #[cfg(test)]
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn record_revision_prs(
        &self,
        feature_id: &str,
        revision: u32,
        prs: &[(String, u64)],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for (repo_id, number) in prs {
            let number = i64::try_from(*number)
                .map_err(|_| StoreError::InvalidData("PR number out of range".to_owned()))?;
            sqlx::query(
                "INSERT OR IGNORE INTO feature_delivery_revision_prs
                    (feature_id, revision, repo_id, pr_number) VALUES (?, ?, ?, ?)",
            )
            .bind(feature_id)
            .bind(i64::from(revision))
            .bind(repo_id)
            .bind(number)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_revision_prs(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<Vec<(String, u64)>, StoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT repo_id, pr_number FROM feature_delivery_revision_prs
             WHERE feature_id = ? AND revision = ? ORDER BY repo_id, pr_number",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|(repo, number)| {
                let number = u64::try_from(number)
                    .map_err(|_| StoreError::InvalidData("invalid PR number".to_owned()))?;
                Ok((repo, number))
            })
            .collect()
    }

    pub async fn reopen_preparation_pending(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM feature_delivery_reopens
                           WHERE feature_id = ? AND revision = ? AND prepared = 0)",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn mark_reopen_prepared(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE feature_delivery_reopens SET prepared = 1 WHERE feature_id = ? AND revision = ?")
            .bind(feature_id)
            .bind(i64::from(revision))
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn current_delivery_revision(
        &self,
        feature_id: &str,
    ) -> Result<Option<DeliveryRevisionRecord>, StoreError> {
        let row = sqlx::query_as::<_, RevisionRow>(
            "SELECT feature_id, revision, status, reason, waiver_reason, created_at
             FROM feature_delivery_revisions
             WHERE feature_id = ?
             ORDER BY revision DESC
             LIMIT 1",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(DeliveryRevisionRecord::try_from).transpose()
    }

    pub async fn insert_delivery_revision(
        &self,
        revision: &DeliveryRevisionRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_delivery_revisions (
                feature_id, revision, status, reason, waiver_reason, created_at
             ) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, revision) DO UPDATE SET
                status = excluded.status,
                reason = COALESCE(excluded.reason, feature_delivery_revisions.reason),
                waiver_reason = COALESCE(excluded.waiver_reason, feature_delivery_revisions.waiver_reason)",
        )
        .bind(&revision.feature_id)
        .bind(i64::from(revision.revision))
        .bind(&revision.status)
        .bind(&revision.reason)
        .bind(&revision.waiver_reason)
        .bind(&revision.created_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn supersede_revisions_before(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE feature_delivery_revisions
             SET status = 'superseded'
             WHERE feature_id = ? AND revision < ? AND status = 'active'",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn replace_checklist(
        &self,
        feature_id: &str,
        revision: u32,
        items: &[ChecklistItemRecord],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("DELETE FROM feature_checklist_items WHERE feature_id = ? AND revision = ?")
            .bind(feature_id)
            .bind(i64::from(revision))
            .execute(&mut *tx)
            .await?;
        for item in items {
            let id = if item.id.is_empty() {
                new_ulid()
            } else {
                item.id.clone()
            };
            sqlx::query(
                "INSERT INTO feature_checklist_items (
                    id, feature_id, revision, criterion_id, repo_id, steps_json, expected_result,
                    reason, status, detail
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(feature_id)
            .bind(i64::from(revision))
            .bind(&item.criterion_id)
            .bind(&item.repo_id)
            .bind(&item.steps_json)
            .bind(&item.expected_result)
            .bind(&item.reason)
            .bind(&item.status)
            .bind(&item.detail)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_checklist(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<Vec<ChecklistItemRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ChecklistRow>(
            "SELECT id, feature_id, revision, criterion_id, repo_id, steps_json, expected_result,
                    reason, status, detail
             FROM feature_checklist_items
             WHERE feature_id = ? AND revision = ?
             ORDER BY criterion_id ASC",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(ChecklistItemRecord::try_from)
            .collect()
    }

    pub async fn set_checklist_item_status(
        &self,
        feature_id: &str,
        revision: u32,
        criterion_id: &str,
        status: &str,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE feature_checklist_items
             SET status = ?, detail = COALESCE(?, detail)
             WHERE feature_id = ? AND revision = ? AND criterion_id = ?",
        )
        .bind(status)
        .bind(detail)
        .bind(feature_id)
        .bind(i64::from(revision))
        .bind(criterion_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn ensure_pr_reconciliation(
        &self,
        row: &PrReconciliationRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR IGNORE INTO feature_pr_reconciliations (
                feature_id, revision, repo_id, pr_number, action, status, notice_json, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.feature_id)
        .bind(i64::from(row.revision))
        .bind(&row.repo_id)
        .bind(i64::try_from(row.pr_number).unwrap_or(i64::MAX))
        .bind(&row.action)
        .bind(&row.status)
        .bind(&row.notice_json)
        .bind(now_rfc3339())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_pending_pr_reconciliations(
        &self,
        feature_id: &str,
    ) -> Result<Vec<PrReconciliationRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ReconciliationRow>(
            "SELECT feature_id, revision, repo_id, pr_number, action, status, notice_json
             FROM feature_pr_reconciliations
             WHERE feature_id = ? AND status = 'pending'
               AND (action != 'clear_notice' OR EXISTS (
                   SELECT 1 FROM feature_delivery_revisions delivery
                   WHERE delivery.feature_id = feature_pr_reconciliations.feature_id
                     AND delivery.revision = feature_pr_reconciliations.revision
                     AND ((delivery.status = 'active' AND delivery.confirmation_pending = 1)
                          OR delivery.status = 'confirmed')
                     AND delivery.revision = (SELECT MAX(revision) FROM feature_delivery_revisions
                                               WHERE feature_id = delivery.feature_id)
               ))
             ORDER BY revision ASC, repo_id ASC, pr_number ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(PrReconciliationRecord::try_from)
            .collect()
    }

    pub async fn list_pr_reconciliations_for_revision(
        &self,
        feature_id: &str,
        revision: u32,
        action: &str,
    ) -> Result<Vec<PrReconciliationRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ReconciliationRow>(
            "SELECT feature_id, revision, repo_id, pr_number, action, status, notice_json
             FROM feature_pr_reconciliations
             WHERE feature_id = ? AND revision = ? AND action = ?
             ORDER BY repo_id ASC, pr_number ASC",
        )
        .bind(feature_id)
        .bind(i64::from(revision))
        .bind(action)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(PrReconciliationRecord::try_from)
            .collect()
    }

    pub async fn mark_pr_reconciliation_done(
        &self,
        feature_id: &str,
        revision: u32,
        repo_id: &str,
        pr_number: u64,
        action: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE feature_pr_reconciliations
             SET status = 'done', updated_at = ?
             WHERE feature_id = ? AND revision = ? AND repo_id = ? AND pr_number = ? AND action = ?",
        )
        .bind(now_rfc3339())
        .bind(feature_id)
        .bind(i64::from(revision))
        .bind(repo_id)
        .bind(i64::try_from(pr_number).unwrap_or(i64::MAX))
        .bind(action)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn upsert_performance(&self, row: &NewPerformance) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO agent_performance (
                id, feature_id, execution_key, run_key, step_id, provider, model, role, repo_id,
                change_kind, verification_first_attempt, review_first_attempt, cycles, execution_ms,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, created_at,
                task_id
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, execution_key) DO UPDATE SET
                execution_ms = COALESCE(agent_performance.execution_ms, excluded.execution_ms),
                change_kind = COALESCE(agent_performance.change_kind, excluded.change_kind),
                input_tokens = CASE
                    WHEN excluded.input_tokens IS NULL THEN agent_performance.input_tokens
                    WHEN agent_performance.input_tokens IS NULL THEN excluded.input_tokens
                    WHEN excluded.input_tokens > agent_performance.input_tokens THEN excluded.input_tokens
                    ELSE agent_performance.input_tokens
                END,
                output_tokens = CASE
                    WHEN excluded.output_tokens IS NULL THEN agent_performance.output_tokens
                    WHEN agent_performance.output_tokens IS NULL THEN excluded.output_tokens
                    WHEN excluded.output_tokens > agent_performance.output_tokens THEN excluded.output_tokens
                    ELSE agent_performance.output_tokens
                END,
                cache_read_tokens = CASE
                    WHEN excluded.cache_read_tokens IS NULL THEN agent_performance.cache_read_tokens
                    WHEN agent_performance.cache_read_tokens IS NULL THEN excluded.cache_read_tokens
                    WHEN excluded.cache_read_tokens > agent_performance.cache_read_tokens THEN excluded.cache_read_tokens
                    ELSE agent_performance.cache_read_tokens
                END,
                cache_write_tokens = CASE
                    WHEN excluded.cache_write_tokens IS NULL THEN agent_performance.cache_write_tokens
                    WHEN agent_performance.cache_write_tokens IS NULL THEN excluded.cache_write_tokens
                    WHEN excluded.cache_write_tokens > agent_performance.cache_write_tokens THEN excluded.cache_write_tokens
                    ELSE agent_performance.cache_write_tokens
                END,
                cost_usd = CASE
                    WHEN excluded.cost_usd IS NULL THEN agent_performance.cost_usd
                    WHEN agent_performance.cost_usd IS NULL THEN excluded.cost_usd
                    WHEN excluded.cost_usd > agent_performance.cost_usd THEN excluded.cost_usd
                    ELSE agent_performance.cost_usd
                END",
        )
        .bind(new_ulid())
        .bind(&row.feature_id)
        .bind(&row.execution_key)
        .bind(&row.run_key)
        .bind(&row.step_id)
        .bind(&row.provider)
        .bind(&row.model)
        .bind(&row.role)
        .bind(&row.repo_id)
        .bind(&row.change_kind)
        .bind(i64::from(row.cycles))
        .bind(row.execution_ms)
        .bind(row.input_tokens)
        .bind(row.output_tokens)
        .bind(row.cache_read_tokens)
        .bind(row.cache_write_tokens)
        .bind(row.cost_usd)
        .bind(now_rfc3339())
        .bind(&row.task_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_performance(
        &self,
        feature_id: &str,
    ) -> Result<Vec<PerformanceRecord>, StoreError> {
        let rows = sqlx::query_as::<_, PerformanceRow>(
            "SELECT id, feature_id, execution_key, run_key, step_id, provider, model, role, repo_id,
                    change_kind, verification_first_attempt, review_first_attempt, cycles, execution_ms,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd,
                    task_id
             FROM agent_performance
             WHERE feature_id = ?
             ORDER BY created_at ASC, execution_key ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(PerformanceRecord::try_from).collect()
    }

    pub async fn count_human_tasks(&self, feature_id: &str) -> Result<u32, StoreError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM human_tasks WHERE feature_id = ? AND status = 'resolved'",
        )
        .bind(feature_id)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count).unwrap_or(0))
    }

    pub async fn count_pending_human_tasks(&self, feature_id: &str) -> Result<u32, StoreError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM human_tasks WHERE feature_id = ? AND status = 'pending' AND blocking = 1",
        )
        .bind(feature_id)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count).unwrap_or(0))
    }

    pub async fn agent_performance_columns(&self) -> Result<Vec<String>, StoreError> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM pragma_table_info('agent_performance') ORDER BY cid")
                .fetch_all(self.pool())
                .await?;
        Ok(rows.into_iter().map(|(name,)| name).collect())
    }

    /// Updates the first-attempt gate on write-agent rows for this repo and run.
    /// A failure sticks: a later pass cannot turn 0 back into 1.
    pub async fn set_gate_indicator(
        &self,
        feature_id: &str,
        repo_id: &str,
        cycles: u32,
        run_key: &str,
        gate: &str,
        passed: bool,
    ) -> Result<(), StoreError> {
        let value: i64 = if passed { 1 } else { 0 };
        let sql = match gate {
            "verification" => {
                "UPDATE agent_performance
                 SET verification_first_attempt = CASE
                    WHEN ? = 0 THEN 0
                    WHEN verification_first_attempt = 0 THEN 0
                    WHEN ? = 1 THEN 1
                    ELSE verification_first_attempt
                 END
                 WHERE feature_id = ? AND repo_id = ? AND cycles = ? AND run_key = ?
                   AND execution_key LIKE 'agent:%'"
            }
            "review" => {
                "UPDATE agent_performance
                 SET review_first_attempt = CASE
                    WHEN ? = 0 THEN 0
                    WHEN review_first_attempt = 0 THEN 0
                    WHEN ? = 1 THEN 1
                    ELSE review_first_attempt
                 END
                 WHERE feature_id = ? AND repo_id = ? AND cycles = ? AND run_key = ?
                   AND execution_key LIKE 'agent:%'"
            }
            other => {
                return Err(StoreError::InvalidData(format!("unknown gate {other}")));
            }
        };
        sqlx::query(sql)
            .bind(value)
            .bind(value)
            .bind(feature_id)
            .bind(repo_id)
            .bind(i64::from(cycles))
            .bind(run_key)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn set_review_indicator_on_execution(
        &self,
        feature_id: &str,
        execution_key: &str,
        passed: bool,
    ) -> Result<(), StoreError> {
        let value: i64 = if passed { 1 } else { 0 };
        sqlx::query(
            "UPDATE agent_performance
             SET review_first_attempt = CASE
                WHEN ? = 0 THEN 0
                WHEN review_first_attempt = 0 THEN 0
                ELSE 1
             END
             WHERE feature_id = ? AND execution_key = ?",
        )
        .bind(value)
        .bind(feature_id)
        .bind(execution_key)
        .execute(self.pool())
        .await?;
        Ok(())
    }
}

#[derive(Debug, sqlx::FromRow)]
struct FindingRow {
    feature_id: String,
    finding_id: String,
    repo_id: String,
    file_path: String,
    category: String,
    title_normalized: String,
    human_resolution: Option<String>,
}

impl From<FindingRow> for FindingRecord {
    fn from(row: FindingRow) -> Self {
        Self {
            feature_id: row.feature_id,
            finding_id: row.finding_id,
            repo_id: row.repo_id,
            file_path: row.file_path,
            category: row.category,
            title_normalized: row.title_normalized,
            human_resolution: row.human_resolution,
        }
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ObservationRow {
    id: String,
    feature_id: String,
    finding_id: String,
    repo_id: String,
    step_id: String,
    cycle: i64,
    execution_key: String,
    severity: String,
    line: i64,
    title: String,
    detail: String,
    recommendation: String,
    blocking: i64,
    status: String,
    decision: Option<String>,
    decision_reason: Option<String>,
    created_at: String,
}

impl TryFrom<ObservationRow> for FindingObservationRecord {
    type Error = StoreError;
    fn try_from(row: ObservationRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            finding_id: row.finding_id,
            repo_id: row.repo_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            execution_key: row.execution_key,
            severity: row.severity,
            line: u32_from(row.line, "line")?,
            title: row.title,
            detail: row.detail,
            recommendation: row.recommendation,
            blocking: row.blocking != 0,
            status: row.status,
            decision: row.decision,
            decision_reason: row.decision_reason,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ResponseRow {
    id: String,
    feature_id: String,
    finding_id: String,
    cycle: i64,
    execution_key: String,
    status: String,
    description: String,
    reproduction_test: Option<String>,
    reproduction_result: Option<String>,
    created_at: String,
}

impl TryFrom<ResponseRow> for FindingResponseRecord {
    type Error = StoreError;
    fn try_from(row: ResponseRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            finding_id: row.finding_id,
            cycle: u32_from(row.cycle, "cycle")?,
            execution_key: row.execution_key,
            status: row.status,
            description: row.description,
            reproduction_test: row.reproduction_test,
            reproduction_result: row.reproduction_result,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct AttemptRow {
    id: String,
    feature_id: String,
    repo_id: String,
    step_id: String,
    cycle: i64,
    execution_key: String,
    stage: String,
    agent_id: String,
    provider: String,
    model: Option<String>,
    status: String,
    findings_json: String,
    summary: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

impl TryFrom<AttemptRow> for RepairAttemptRecord {
    type Error = StoreError;
    fn try_from(row: AttemptRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            repo_id: row.repo_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            execution_key: row.execution_key,
            stage: row.stage,
            agent_id: row.agent_id,
            provider: row.provider,
            model: row.model,
            status: row.status,
            findings_json: row.findings_json,
            summary: row.summary,
            started_at: row.started_at,
            finished_at: row.finished_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct CursorRow {
    feature_id: String,
    execution_key: String,
    revision: i64,
    resume_step_index: i64,
    end_step_index: i64,
    visible_cycle: i64,
    kind: String,
    agent_id: String,
    status: String,
}

impl TryFrom<CursorRow> for ExecutionCursorRecord {
    type Error = StoreError;
    fn try_from(row: CursorRow) -> Result<Self, Self::Error> {
        Ok(Self {
            feature_id: row.feature_id,
            execution_key: row.execution_key,
            revision: u32_from(row.revision, "revision")?,
            resume_step_index: row.resume_step_index,
            end_step_index: row.end_step_index,
            visible_cycle: u32_from(row.visible_cycle, "cycle")?,
            kind: row.kind,
            agent_id: row.agent_id,
            status: row.status,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct RevisionRow {
    feature_id: String,
    revision: i64,
    status: String,
    reason: Option<String>,
    waiver_reason: Option<String>,
    created_at: String,
}

impl TryFrom<RevisionRow> for DeliveryRevisionRecord {
    type Error = StoreError;
    fn try_from(row: RevisionRow) -> Result<Self, Self::Error> {
        Ok(Self {
            feature_id: row.feature_id,
            revision: u32_from(row.revision, "revision")?,
            status: row.status,
            reason: row.reason,
            waiver_reason: row.waiver_reason,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ChecklistRow {
    id: String,
    feature_id: String,
    revision: i64,
    criterion_id: String,
    repo_id: Option<String>,
    steps_json: String,
    expected_result: String,
    reason: Option<String>,
    status: String,
    detail: Option<String>,
}

impl TryFrom<ChecklistRow> for ChecklistItemRecord {
    type Error = StoreError;
    fn try_from(row: ChecklistRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            revision: u32_from(row.revision, "revision")?,
            criterion_id: row.criterion_id,
            repo_id: row.repo_id,
            steps_json: row.steps_json,
            expected_result: row.expected_result,
            reason: row.reason,
            status: row.status,
            detail: row.detail,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ReconciliationRow {
    feature_id: String,
    revision: i64,
    repo_id: String,
    pr_number: i64,
    action: String,
    status: String,
    notice_json: Option<String>,
}

impl TryFrom<ReconciliationRow> for PrReconciliationRecord {
    type Error = StoreError;
    fn try_from(row: ReconciliationRow) -> Result<Self, Self::Error> {
        let pr_number = u64::try_from(row.pr_number)
            .map_err(|_| StoreError::InvalidData("invalid pr number".to_owned()))?;
        Ok(Self {
            feature_id: row.feature_id,
            revision: u32_from(row.revision, "revision")?,
            repo_id: row.repo_id,
            pr_number,
            action: row.action,
            status: row.status,
            notice_json: row.notice_json,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct PerformanceRow {
    id: String,
    feature_id: String,
    execution_key: String,
    run_key: String,
    step_id: String,
    provider: String,
    model: Option<String>,
    role: String,
    repo_id: Option<String>,
    change_kind: Option<String>,
    verification_first_attempt: Option<i64>,
    review_first_attempt: Option<i64>,
    cycles: i64,
    execution_ms: Option<i64>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
    cost_usd: Option<f64>,
    task_id: Option<String>,
}

impl TryFrom<PerformanceRow> for PerformanceRecord {
    type Error = StoreError;
    fn try_from(row: PerformanceRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            execution_key: row.execution_key,
            run_key: row.run_key,
            step_id: row.step_id,
            provider: row.provider,
            model: row.model,
            role: row.role,
            repo_id: row.repo_id,
            change_kind: row.change_kind,
            verification_first_attempt: row.verification_first_attempt,
            review_first_attempt: row.review_first_attempt,
            cycles: u32_from(row.cycles, "cycles")?,
            execution_ms: row.execution_ms,
            input_tokens: row.input_tokens,
            output_tokens: row.output_tokens,
            cache_read_tokens: row.cache_read_tokens,
            cache_write_tokens: row.cache_write_tokens,
            cost_usd: row.cost_usd,
            task_id: row.task_id,
        })
    }
}
