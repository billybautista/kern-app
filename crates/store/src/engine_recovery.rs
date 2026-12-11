//! Durable recovery for F-11d: per-repo turns, atomic failure decisions and
//! workflow start.
//!
//! Each method commits its decision in one SQLite transaction so a restart
//! cannot observe a failure without its jump.

use std::str::FromStr;

use kern_core::{FeatureCommand, FeatureStatus, HumanTaskResponse, Redactor, format_rfc3339_ms};
use serde_json::Value;

use crate::db::{Store, new_ulid, now_epoch_ms};
use crate::engine_state::{FeatureStepRecord, FeatureStepRow, StepStatus, UpsertFeatureStep};
use crate::error::StoreError;
use crate::human_tasks::{
    HumanTaskRecord, cancel_human_task_tx, insert_technical_block_task_tx, respond_human_task_tx,
};
use crate::models::Feature;
use crate::transition::{apply_feature_command_tx, load_feature_tx};

const WORKFLOW_GATE_STEP: &str = "workflow";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoTurnStatus {
    Pending,
    Running,
    Done,
    Failed,
    Uncertain,
}

impl RepoTurnStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            RepoTurnStatus::Pending => "pending",
            RepoTurnStatus::Running => "running",
            RepoTurnStatus::Done => "done",
            RepoTurnStatus::Failed => "failed",
            RepoTurnStatus::Uncertain => "uncertain",
        }
    }

    fn parse(value: &str) -> Result<Self, StoreError> {
        match value {
            "pending" => Ok(RepoTurnStatus::Pending),
            "running" => Ok(RepoTurnStatus::Running),
            "done" => Ok(RepoTurnStatus::Done),
            "failed" => Ok(RepoTurnStatus::Failed),
            "uncertain" => Ok(RepoTurnStatus::Uncertain),
            other => Err(StoreError::InvalidData(format!(
                "unknown repo turn status: {other}"
            ))),
        }
    }

    const fn is_terminal(self) -> bool {
        matches!(
            self,
            RepoTurnStatus::Done | RepoTurnStatus::Failed | RepoTurnStatus::Uncertain
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureStepRepoTurnRecord {
    pub id: String,
    pub feature_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub repo_id: String,
    pub repo_name: String,
    pub agent_id: String,
    pub permission: String,
    pub status: RepoTurnStatus,
    pub prompt_text: String,
    pub output_json: Option<String>,
    pub findings_json: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// Automatic recoveries since the turn last finished or the user resumed.
    pub recoveries: u32,
    /// An earlier attempt may have left partial work in the worktree.
    pub interrupted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeginRepoTurn {
    pub feature_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub repo_id: String,
    pub repo_name: String,
    pub agent_id: String,
    pub permission: String,
    pub prompt_text: String,
}

/// How a persisted repo turn may continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoTurnUpdate {
    Running,
    Done {
        output_json: String,
    },
    Failed {
        findings_json: String,
    },
    Uncertain,
    /// Clean pause: the provider was interrupted before it produced a result.
    Pending,
    /// A write turn was paused: it runs again, and the worktree may hold part of its work.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepFailureAction {
    /// Count this failure once when the stored counter still equals `expected_count`.
    Jump { expected_count: u32 },
    /// Persist the failure and block the feature together.
    Block { reason: String, logical_key: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepFailureReceipt {
    pub step: FeatureStepRecord,
    pub cycle_count: u32,
    pub feature: Feature,
    pub decision_applied: bool,
    pub technical_task: Option<HumanTaskRecord>,
}

/// Result of blocking a feature for a technical reason in one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct TechnicalBlockReceipt {
    pub feature: Feature,
    /// `false` when the feature was already `blocked` and only the task was ensured.
    pub status_changed: bool,
    /// Human Tasks that were pending and got cancelled because the feature can no
    /// longer act on their answers.
    pub cancelled_tasks: Vec<crate::human_tasks::RespondHumanTaskReceipt>,
    pub task: HumanTaskRecord,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnableWorkflowReceipt {
    pub feature: Feature,
    pub newly_started: bool,
    /// The workflow gate a task created before Kern started tasks itself was waiting on.
    pub resolved_task: Option<crate::human_tasks::RespondHumanTaskReceipt>,
}

/// Workflow and models fixed by the first start of a task that had none of its own.
#[derive(Debug, Clone)]
pub struct StartSnapshot {
    pub name: String,
    pub source: String,
    pub yaml: String,
    pub model_json: String,
}

/// Everything the first start of a task writes, in one transaction.
#[derive(Debug, Clone, Default)]
pub struct StartWorkflow {
    pub snapshot: Option<StartSnapshot>,
}

#[derive(Debug, sqlx::FromRow)]
struct RepoTurnRow {
    id: String,
    feature_id: String,
    step_id: String,
    cycle: i64,
    execution_key: String,
    repo_id: String,
    repo_name: String,
    agent_id: String,
    permission: String,
    status: String,
    prompt_text: String,
    output_json: Option<String>,
    findings_json: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    recoveries: i64,
    interrupted: i64,
}

impl TryFrom<RepoTurnRow> for FeatureStepRepoTurnRecord {
    type Error = StoreError;

    fn try_from(row: RepoTurnRow) -> Result<Self, Self::Error> {
        let cycle = u32::try_from(row.cycle).map_err(|_| {
            StoreError::InvalidData(format!("invalid repo turn cycle: {}", row.cycle))
        })?;
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            step_id: row.step_id,
            cycle,
            execution_key: row.execution_key,
            repo_id: row.repo_id,
            repo_name: row.repo_name,
            agent_id: row.agent_id,
            permission: row.permission,
            status: RepoTurnStatus::parse(&row.status)?,
            prompt_text: row.prompt_text,
            output_json: row.output_json,
            findings_json: row.findings_json,
            started_at: row.started_at,
            finished_at: row.finished_at,
            recoveries: u32::try_from(row.recoveries).unwrap_or(u32::MAX),
            interrupted: row.interrupted != 0,
        })
    }
}

impl Store {
    pub async fn ensure_repo_turn(
        &self,
        input: BeginRepoTurn,
    ) -> Result<FeatureStepRepoTurnRecord, StoreError> {
        if !matches!(input.permission.as_str(), "read" | "write") {
            return Err(StoreError::InvalidData(format!(
                "invalid repo turn permission '{}'",
                input.permission
            )));
        }
        let mut tx = self.begin_write().await?;
        let result = async {
            sqlx::query(
                "INSERT OR IGNORE INTO feature_step_repo_turns (
                    id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id, permission,
                    status, prompt_text, output_json, findings_json, started_at, finished_at
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, NULL, NULL, NULL, NULL)",
            )
            .bind(new_ulid())
            .bind(&input.feature_id)
            .bind(&input.step_id)
            .bind(i64::from(input.cycle))
            .bind(&input.execution_key)
            .bind(&input.repo_id)
            .bind(&input.repo_name)
            .bind(&input.agent_id)
            .bind(&input.permission)
            .bind(&input.prompt_text)
            .execute(&mut *tx)
            .await?;
            load_repo_turn_tx(
                &mut tx,
                &input.feature_id,
                &input.step_id,
                input.cycle,
                &input.execution_key,
                &input.repo_id,
            )
            .await?
            .ok_or_else(|| StoreError::NotFound("repo turn missing after insert".to_owned()))
        }
        .await;
        finish_tx(tx, result).await
    }

    pub async fn update_repo_turn(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
        execution_key: &str,
        repo_id: &str,
        update: RepoTurnUpdate,
    ) -> Result<FeatureStepRepoTurnRecord, StoreError> {
        let now = now_rfc3339_ms()?;
        let mut tx = self.begin_write().await?;
        let result = async {
            let current =
                load_repo_turn_tx(&mut tx, feature_id, step_id, cycle, execution_key, repo_id)
                    .await?
                    .ok_or_else(|| {
                        StoreError::NotFound(format!(
                            "repo turn {feature_id}/{step_id}/{cycle}/{repo_id}"
                        ))
                    })?;
            if current.status.is_terminal() {
                return Ok(current);
            }
            let marks_interrupted = matches!(update, RepoTurnUpdate::Interrupted);
            let (status, output, findings, started, finished) = match update {
                RepoTurnUpdate::Running => (
                    RepoTurnStatus::Running,
                    current.output_json.clone(),
                    current.findings_json.clone(),
                    Some(current.started_at.clone().unwrap_or_else(|| now.clone())),
                    None,
                ),
                RepoTurnUpdate::Pending => (RepoTurnStatus::Pending, None, None, None, None),
                RepoTurnUpdate::Interrupted => (RepoTurnStatus::Pending, None, None, None, None),
                RepoTurnUpdate::Done { output_json } => (
                    RepoTurnStatus::Done,
                    Some(output_json),
                    current.findings_json.clone(),
                    current.started_at.clone().or_else(|| Some(now.clone())),
                    Some(now.clone()),
                ),
                RepoTurnUpdate::Failed { findings_json } => (
                    RepoTurnStatus::Failed,
                    current.output_json.clone(),
                    Some(findings_json),
                    current.started_at.clone().or_else(|| Some(now.clone())),
                    Some(now.clone()),
                ),
                RepoTurnUpdate::Uncertain => (
                    RepoTurnStatus::Uncertain,
                    current.output_json.clone(),
                    current.findings_json.clone(),
                    current.started_at.clone().or_else(|| Some(now.clone())),
                    Some(now.clone()),
                ),
            };
            sqlx::query(
                "UPDATE feature_step_repo_turns
                 SET status = ?, output_json = ?, findings_json = ?, started_at = ?, finished_at = ?,
                     interrupted = CASE WHEN ? THEN 1 ELSE interrupted END
                 WHERE id = ?",
            )
            .bind(status.as_str())
            .bind(&output)
            .bind(&findings)
            .bind(&started)
            .bind(&finished)
            .bind(marks_interrupted)
            .bind(&current.id)
            .execute(&mut *tx)
            .await?;
            load_repo_turn_tx(&mut tx, feature_id, step_id, cycle, execution_key, repo_id)
                .await?
                .ok_or_else(|| StoreError::NotFound("repo turn missing after update".to_owned()))
        }
        .await;
        finish_tx(tx, result).await
    }

    pub async fn list_repo_turns(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<Vec<FeatureStepRepoTurnRecord>, StoreError> {
        let rows = sqlx::query_as::<_, RepoTurnRow>(
            "SELECT id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id, permission,
                    status, prompt_text, output_json, findings_json, started_at, finished_at,
                    recoveries, interrupted
             FROM feature_step_repo_turns
             WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ''
             ORDER BY id ASC",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FeatureStepRepoTurnRecord::try_from)
            .collect()
    }

    /// Forgets the result of one run of a step, so that it runs again from the start.
    /// Its turns go too: their saved prompts describe code that changed.
    /// `approval_key` also retires the answer the user gave in it: it stays in the
    /// history, but the next run asks again.
    pub async fn restart_feature_step(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
        execution_key: &str,
        approval_key: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let result = async {
            reset_step_tx(&mut tx, feature_id, step_id, cycle, execution_key).await?;
            if let Some(key) = approval_key {
                sqlx::query(
                    "UPDATE human_tasks SET logical_key = 'retired:' || id || ':' || logical_key
                     WHERE feature_id = ? AND logical_key = ?",
                )
                .bind(feature_id)
                .bind(key)
                .execute(&mut *tx)
                .await?;
            }
            Ok(())
        }
        .await;
        finish_tx(tx, result).await
    }

    /// Inserts done turns from a pre-0006 step aggregate (`{"repos":[...]}`) when
    /// this step has no per-repo rows yet. Existing rows are left untouched.
    pub async fn materialize_legacy_repo_turns(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<Vec<FeatureStepRepoTurnRecord>, StoreError> {
        let existing = self.list_repo_turns(feature_id, step_id, cycle).await?;
        if !existing.is_empty() {
            return Ok(existing);
        }
        let Some(step) = self.get_feature_step(feature_id, step_id, cycle).await? else {
            return Ok(Vec::new());
        };
        let Some(raw) = step.output_json else {
            return Ok(Vec::new());
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return Ok(Vec::new());
        };
        let Some(repos) = value.get("repos").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        let now = now_rfc3339_ms()?;
        let mut tx = self.begin_write().await?;
        let result = async {
            for repo in repos {
                let Some(repo_id) = repo.get("repoId").and_then(Value::as_str) else {
                    continue;
                };
                if repo_id.is_empty() {
                    continue;
                }
                let repo_name = repo
                    .get("repoName")
                    .and_then(Value::as_str)
                    .unwrap_or(repo_id);
                let output = serde_json::to_string(repo)?;
                sqlx::query(
                    "INSERT OR IGNORE INTO feature_step_repo_turns (
                        id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id, permission,
                        status, prompt_text, output_json, findings_json, started_at, finished_at
                     ) VALUES (?, ?, ?, ?, '', ?, ?, 'legacy', 'read', 'done', '', ?, NULL, ?, ?)",
                )
                .bind(new_ulid())
                .bind(feature_id)
                .bind(step_id)
                .bind(i64::from(cycle))
                .bind(repo_id)
                .bind(repo_name)
                .bind(output)
                .bind(&now)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            }
            let rows = sqlx::query_as::<_, RepoTurnRow>(
                "SELECT id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id, permission,
                        status, prompt_text, output_json, findings_json, started_at, finished_at,
                    recoveries, interrupted
                 FROM feature_step_repo_turns
                 WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ''
                 ORDER BY id ASC",
            )
            .bind(feature_id)
            .bind(step_id)
            .bind(i64::from(cycle))
            .fetch_all(&mut *tx)
            .await?;
            rows.into_iter()
                .map(FeatureStepRepoTurnRecord::try_from)
                .collect::<Result<Vec<_>, _>>()
        }
        .await;
        finish_tx(tx, result).await
    }

    pub async fn record_step_failure(
        &self,
        input: UpsertFeatureStep,
        action: StepFailureAction,
        redactor: Option<&Redactor>,
    ) -> Result<StepFailureReceipt, StoreError> {
        self.record_step_failure_inner(input, action, redactor, false, None)
            .await
    }

    /// Same transaction as [`Self::record_step_failure`], plus the retry budget row.
    pub async fn record_step_failure_with_budget(
        &self,
        input: UpsertFeatureStep,
        action: StepFailureAction,
        redactor: Option<&Redactor>,
        budget: &crate::f12b::StepBudgetRecord,
    ) -> Result<StepFailureReceipt, StoreError> {
        self.record_step_failure_inner(input, action, redactor, false, Some(budget))
            .await
    }

    async fn record_step_failure_inner(
        &self,
        input: UpsertFeatureStep,
        action: StepFailureAction,
        redactor: Option<&Redactor>,
        fail_after_step_write: bool,
        budget: Option<&crate::f12b::StepBudgetRecord>,
    ) -> Result<StepFailureReceipt, StoreError> {
        let now_ms = now_epoch_ms();
        let now =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let result = async {
            let mut failed = input;
            failed.status = StepStatus::Failed;
            upsert_step_tx(&mut tx, &failed, &now).await?;
            if fail_after_step_write {
                return Err(StoreError::InvalidData(
                    "injected failure after step write".to_owned(),
                ));
            }
            let feature_id = failed.feature_id.clone();
            let step_id = failed.step_id.clone();
            let (decision_applied, technical_task, feature) = match action {
                StepFailureAction::Jump { expected_count } => {
                    let applied = increment_cycle_once_tx(
                        &mut tx,
                        &feature_id,
                        &step_id,
                        i64::from(expected_count),
                    )
                    .await?;
                    let feature = load_feature_tx(&mut tx, &feature_id).await?;
                    (applied, None, feature)
                }
                StepFailureAction::Block {
                    reason,
                    logical_key,
                } => {
                    let blocked = block_feature_tx(
                        &mut tx,
                        &feature_id,
                        &step_id,
                        &logical_key,
                        &reason,
                        now_ms,
                        redactor,
                    )
                    .await?;
                    (blocked.status_changed, Some(blocked.task), blocked.feature)
                }
            };
            if let Some(budget) = budget {
                upsert_budget_tx(&mut tx, budget).await?;
            }
            let cycle_count = read_cycle_count_tx(&mut tx, &feature_id, &step_id).await?;
            let step = load_step_tx(
                &mut tx,
                &feature_id,
                &step_id,
                failed.cycle,
                &failed.execution_key,
            )
            .await?
            .ok_or_else(|| StoreError::NotFound("step missing after failure".to_owned()))?;
            Ok(StepFailureReceipt {
                step,
                cycle_count,
                feature,
                decision_applied,
                technical_task,
            })
        }
        .await;
        finish_tx(tx, result).await
    }

    /// Blocks `feature_id` for a technical reason from any live status
    /// (`running`, `waiting_for_user`, `paused`, `interrupted`) in one transaction:
    /// cancels every pending Human Task, brings the feature to `running`, applies
    /// `Block`, and ensures the `technical_block` task identified by `logical_key`.
    /// Repeating the call on an already blocked feature reuses the pending task.
    pub async fn block_feature_with_technical_task(
        &self,
        feature_id: &str,
        step: &str,
        logical_key: &str,
        reason: &str,
        redactor: Option<&Redactor>,
    ) -> Result<TechnicalBlockReceipt, StoreError> {
        let now_ms = now_epoch_ms();
        let mut tx = self.begin_write().await?;
        let result = block_feature_tx(
            &mut tx,
            feature_id,
            step,
            logical_key,
            reason,
            now_ms,
            redactor,
        )
        .await;
        finish_tx(tx, result).await
    }

    /// Records that `feature.start` was accepted. The workflow snapshot is written
    /// only the first time. A pending workflow gate is resolved in the same transaction.
    pub async fn enable_workflow_execution(
        &self,
        feature_id: &str,
        start: &StartWorkflow,
        redactor: Option<&Redactor>,
    ) -> Result<EnableWorkflowReceipt, StoreError> {
        let now_ms = now_epoch_ms();
        let now =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let result = async {
            let marked = sqlx::query(
                "UPDATE features SET workflow_started_at = ?
                 WHERE id = ? AND workflow_started_at IS NULL",
            )
            .bind(&now)
            .bind(feature_id)
            .execute(&mut *tx)
            .await?;
            let newly_started = marked.rows_affected() == 1;
            if newly_started {
                if let Some(snapshot) = &start.snapshot {
                    sqlx::query(
                        "INSERT INTO feature_workflows
                            (feature_id, name, source, yaml, model_json, applied_at)
                         VALUES (?, ?, ?, ?, ?, ?)
                         ON CONFLICT(feature_id) DO UPDATE SET
                            name = excluded.name, source = excluded.source,
                            yaml = excluded.yaml, model_json = excluded.model_json,
                            applied_at = excluded.applied_at",
                    )
                    .bind(feature_id)
                    .bind(&snapshot.name)
                    .bind(&snapshot.source)
                    .bind(&snapshot.yaml)
                    .bind(&snapshot.model_json)
                    .bind(&now)
                    .execute(&mut *tx)
                    .await?;
                }
                // A start declines the split the user may have asked for.
                sqlx::query(
                    "UPDATE feature_sizes SET split_after_version = NULL WHERE feature_id = ?",
                )
                .bind(feature_id)
                .execute(&mut *tx)
                .await?;
            }
            let resolved_task = if let Some(task_id) =
                pending_task_id_tx(&mut tx, feature_id, WORKFLOW_GATE_STEP).await?
            {
                Some(
                    respond_human_task_tx(
                        &mut tx,
                        &task_id,
                        HumanTaskResponse {
                            selected_option: Some("start".to_owned()),
                            text: Some("Workflow iniciado".to_owned()),
                            data: None,
                        },
                        &now,
                        redactor,
                    )
                    .await?,
                )
            } else {
                None
            };
            let feature = load_feature_tx(&mut tx, feature_id).await?;
            Ok(EnableWorkflowReceipt {
                feature,
                newly_started,
                resolved_task,
            })
        }
        .await;
        finish_tx(tx, result).await
    }

    /// Explicit `feature.resume` after a cycle-cap block.
    ///
    /// Gives the step a fresh repair budget, advances the monotonic cycle so the
    /// failing checks are not executed again before the developer, and unblocks.
    /// A daemon restart must not call this.
    pub async fn resume_cycle_cap(
        &self,
        feature_id: &str,
        step_id: &str,
        logical_key: &str,
        redactor: Option<&Redactor>,
    ) -> Result<CycleCapResumeReceipt, StoreError> {
        let now_ms = now_epoch_ms();
        let now =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let result = async {
            let feature = load_feature_tx(&mut tx, feature_id).await?;
            if feature.status != "blocked" {
                return Err(StoreError::InvalidState(format!(
                    "feature.resume solo renueva un bloqueo por tope de ciclos; el estado actual es '{}'",
                    feature.status
                )));
            }
            let budget = sqlx::query_as::<_, ResumeBudgetRow>(
                "SELECT same_count, blocked, cause, last_failures_json, repair_step_id
                 FROM feature_step_budgets
                 WHERE feature_id = ? AND step_id = ?",
            )
            .bind(feature_id)
            .bind(step_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(budget) = budget else {
                return Err(StoreError::InvalidState(
                    "la feature no está bloqueada por el tope de ciclos".to_owned(),
                ));
            };
            if budget.blocked == 0 || budget.cause.as_deref() != Some("cycle_cap") {
                return Err(StoreError::InvalidState(
                    "la feature no está bloqueada por el tope de ciclos".to_owned(),
                ));
            }
            let task_id: Option<String> = sqlx::query_scalar(
                "SELECT id FROM human_tasks
                 WHERE feature_id = ? AND logical_key = ? AND status = 'pending'
                 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(feature_id)
            .bind(logical_key)
            .fetch_optional(&mut *tx)
            .await?;
            let cancelled_task = if let Some(task_id) = task_id {
                Some(cancel_human_task_tx(&mut tx, &task_id, &now, redactor).await?.task)
            } else {
                None
            };
            sqlx::query(
                "INSERT INTO feature_step_cycles (feature_id, step_id, count) VALUES (?, ?, 1)
                 ON CONFLICT(feature_id, step_id) DO UPDATE SET count = count + 1",
            )
            .bind(feature_id)
            .bind(step_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE feature_step_budgets
                 SET same_count = 0,
                     distinct_count = 0,
                     last_fingerprint = '',
                     blocked = 0,
                     cause = NULL
                 WHERE feature_id = ? AND step_id = ?",
            )
            .bind(feature_id)
            .bind(step_id)
            .execute(&mut *tx)
            .await?;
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
            let cycle_count = read_cycle_count_tx(&mut tx, feature_id, step_id).await?;
            Ok(CycleCapResumeReceipt {
                feature: receipt.feature,
                cancelled_task,
                cycle_count,
            })
        }
        .await;
        finish_tx(tx, result).await
    }
}

#[derive(Debug, Clone)]
pub struct CycleCapResumeReceipt {
    pub feature: Feature,
    pub cancelled_task: Option<HumanTaskRecord>,
    pub cycle_count: u32,
}

#[derive(Debug, sqlx::FromRow)]
#[allow(dead_code)]
struct ResumeBudgetRow {
    same_count: i64,
    blocked: i64,
    cause: Option<String>,
    #[allow(dead_code)]
    last_failures_json: String,
    #[allow(dead_code)]
    repair_step_id: Option<String>,
}

#[cfg(test)]
impl Store {
    pub async fn record_step_failure_rollback_after_step_write(
        &self,
        input: UpsertFeatureStep,
        action: StepFailureAction,
    ) -> Result<StepFailureReceipt, StoreError> {
        self.record_step_failure_inner(input, action, None, true, None)
            .await
    }
}

async fn block_feature_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step: &str,
    logical_key: &str,
    reason: &str,
    now_ms: i64,
    redactor: Option<&Redactor>,
) -> Result<TechnicalBlockReceipt, StoreError> {
    let now = format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let feature = load_feature_tx(tx, feature_id).await?;
    let status = FeatureStatus::from_str(&feature.status)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;

    let mut cancelled_tasks = Vec::new();
    let status_changed = match status {
        FeatureStatus::Blocked => false,
        FeatureStatus::Running
        | FeatureStatus::WaitingForUser
        | FeatureStatus::Paused
        | FeatureStatus::Interrupted => {
            // A pending answer would drive a step that must not continue; cancelling
            // the last one also moves `waiting_for_user` back to `running`.
            let pending_ids: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM human_tasks
                 WHERE feature_id = ? AND status = 'pending' AND blocking = 1
                 ORDER BY created_at ASC, id ASC",
            )
            .bind(feature_id)
            .fetch_all(&mut **tx)
            .await?;
            for task_id in pending_ids {
                cancelled_tasks.push(cancel_human_task_tx(tx, &task_id, &now, redactor).await?);
            }
            if matches!(status, FeatureStatus::Paused | FeatureStatus::Interrupted) {
                apply_feature_command_tx(
                    tx,
                    feature_id,
                    FeatureCommand::Resume,
                    now_ms,
                    redactor,
                    #[cfg(test)]
                    None,
                )
                .await?;
            }
            apply_feature_command_tx(
                tx,
                feature_id,
                FeatureCommand::Block {
                    reason: reason.to_owned(),
                },
                now_ms,
                redactor,
                #[cfg(test)]
                None,
            )
            .await?;
            true
        }
        FeatureStatus::Completed | FeatureStatus::Failed | FeatureStatus::Cancelled => {
            return Err(StoreError::InvalidState(format!(
                "cannot block feature {feature_id} from status '{}'",
                feature.status
            )));
        }
    };

    let title = format!("Bloqueo técnico en paso '{step}'");
    let task = insert_technical_block_task_tx(
        tx,
        feature_id,
        step,
        Some(logical_key),
        &title,
        reason,
        &now,
        redactor,
    )
    .await?;
    let feature = load_feature_tx(tx, feature_id).await?;
    Ok(TechnicalBlockReceipt {
        feature,
        status_changed,
        cancelled_tasks,
        task,
    })
}

async fn finish_tx<T>(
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

fn now_rfc3339_ms() -> Result<String, StoreError> {
    format_rfc3339_ms(now_epoch_ms()).map_err(|err| StoreError::InvalidData(err.to_string()))
}

async fn load_repo_turn_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    execution_key: &str,
    repo_id: &str,
) -> Result<Option<FeatureStepRepoTurnRecord>, StoreError> {
    let row = sqlx::query_as::<_, RepoTurnRow>(
        "SELECT id, feature_id, step_id, cycle, execution_key, repo_id, repo_name, agent_id, permission,
                status, prompt_text, output_json, findings_json, started_at, finished_at,
                    recoveries, interrupted
         FROM feature_step_repo_turns
         WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ? AND repo_id = ?",
    )
    .bind(feature_id)
    .bind(step_id)
    .bind(i64::from(cycle))
    .bind(execution_key)
    .bind(repo_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(FeatureStepRepoTurnRecord::try_from).transpose()
}

async fn upsert_step_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    input: &UpsertFeatureStep,
    now: &str,
) -> Result<(), StoreError> {
    let started_at = if matches!(
        input.status,
        StepStatus::Running | StepStatus::Done | StepStatus::Failed
    ) {
        Some(now.to_owned())
    } else {
        None
    };
    let finished_at = if matches!(
        input.status,
        StepStatus::Done | StepStatus::Failed | StepStatus::Skipped
    ) {
        Some(now.to_owned())
    } else {
        None
    };
    sqlx::query(
        "INSERT INTO feature_steps (
            id, feature_id, step_index, step_id, cycle, execution_key, status,
            output_json, findings_json, started_at, finished_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(feature_id, step_id, cycle, execution_key) DO UPDATE SET
            step_index = excluded.step_index,
            status = excluded.status,
            output_json = COALESCE(excluded.output_json, feature_steps.output_json),
            findings_json = COALESCE(excluded.findings_json, feature_steps.findings_json),
            started_at = COALESCE(feature_steps.started_at, excluded.started_at),
            finished_at = COALESCE(excluded.finished_at, feature_steps.finished_at)",
    )
    .bind(new_ulid())
    .bind(&input.feature_id)
    .bind(input.step_index)
    .bind(&input.step_id)
    .bind(i64::from(input.cycle))
    .bind(&input.execution_key)
    .bind(input.status.as_str())
    .bind(&input.output_json)
    .bind(&input.findings_json)
    .bind(&started_at)
    .bind(&finished_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn load_step_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    execution_key: &str,
) -> Result<Option<FeatureStepRecord>, StoreError> {
    let row = sqlx::query_as::<_, FeatureStepRow>(
        "SELECT id, feature_id, step_index, step_id, cycle, execution_key, status,
                output_json, findings_json, started_at, finished_at
         FROM feature_steps
         WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?",
    )
    .bind(feature_id)
    .bind(step_id)
    .bind(i64::from(cycle))
    .bind(execution_key)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(FeatureStepRecord::try_from).transpose()
}

async fn read_cycle_count_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
) -> Result<u32, StoreError> {
    let count: Option<i64> = sqlx::query_scalar(
        "SELECT count FROM feature_step_cycles WHERE feature_id = ? AND step_id = ?",
    )
    .bind(feature_id)
    .bind(step_id)
    .fetch_optional(&mut **tx)
    .await?;
    match count {
        Some(value) => u32::try_from(value)
            .map_err(|_| StoreError::InvalidData(format!("cycle overflow: {value}"))),
        None => Ok(0),
    }
}

async fn upsert_budget_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    budget: &crate::f12b::StepBudgetRecord,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO feature_step_budgets (
            feature_id, step_id, same_count, distinct_count, last_fingerprint,
            last_failures_json, blocked, repair_step_id, cause
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(feature_id, step_id) DO UPDATE SET
            same_count = excluded.same_count,
            distinct_count = excluded.distinct_count,
            last_fingerprint = excluded.last_fingerprint,
            last_failures_json = excluded.last_failures_json,
            blocked = excluded.blocked,
            repair_step_id = excluded.repair_step_id,
            cause = excluded.cause",
    )
    .bind(&budget.feature_id)
    .bind(&budget.step_id)
    .bind(i64::from(budget.same_count))
    .bind(i64::from(budget.distinct_count))
    .bind(&budget.last_fingerprint)
    .bind(&budget.last_failures_json)
    .bind(i64::from(u8::from(budget.blocked)))
    .bind(&budget.repair_step_id)
    .bind(&budget.cause)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Increments the counter only when it still equals `expected`. Returns whether this call counted.
async fn increment_cycle_once_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
    expected: i64,
) -> Result<bool, StoreError> {
    let current = read_cycle_count_tx(tx, feature_id, step_id).await?;
    if i64::from(current) != expected {
        return Ok(false);
    }
    if current == 0 {
        let inserted = sqlx::query(
            "INSERT INTO feature_step_cycles (feature_id, step_id, count) VALUES (?, ?, 1)
             ON CONFLICT(feature_id, step_id) DO UPDATE SET
                count = feature_step_cycles.count + 1
             WHERE feature_step_cycles.count = 0",
        )
        .bind(feature_id)
        .bind(step_id)
        .execute(&mut **tx)
        .await?;
        return Ok(inserted.rows_affected() > 0);
    }
    let updated = sqlx::query(
        "UPDATE feature_step_cycles
         SET count = count + 1
         WHERE feature_id = ? AND step_id = ? AND count = ?",
    )
    .bind(feature_id)
    .bind(step_id)
    .bind(expected)
    .execute(&mut **tx)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Puts one execution of a step back to pending and forgets its repo turns.
pub(crate) async fn reset_step_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    execution_key: &str,
) -> Result<(), StoreError> {
    for query in [
        "UPDATE feature_steps
         SET status = 'pending', output_json = NULL, findings_json = NULL,
             started_at = NULL, finished_at = NULL
         WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?",
        "DELETE FROM feature_step_repo_turns
         WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?",
    ] {
        sqlx::query(query)
            .bind(feature_id)
            .bind(step_id)
            .bind(i64::from(cycle))
            .bind(execution_key)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn pending_task_id_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step: &str,
) -> Result<Option<String>, StoreError> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM human_tasks
         WHERE feature_id = ? AND step = ? AND status = 'pending' AND blocking = 1
         ORDER BY created_at ASC, id ASC
         LIMIT 1",
    )
    .bind(feature_id)
    .bind(step)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::FeatureStatus;

    use super::*;
    use crate::models::NewWorkspace;

    async fn running_feature() -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let ws = store
            .create_workspace(NewWorkspace {
                name: "Recovery".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap();
        let (feature, _) = store
            .create_running_feature_at(
                &ws.workspace.id,
                "Feature",
                "desc",
                "checks",
                1_700_000_000_000,
            )
            .await
            .unwrap();
        (dir, store, feature.id)
    }

    fn failed_step(feature_id: &str) -> UpsertFeatureStep {
        UpsertFeatureStep {
            feature_id: feature_id.to_owned(),
            step_index: 3,
            step_id: "checks".to_owned(),
            cycle: 1,
            execution_key: String::new(),
            status: StepStatus::Failed,
            output_json: None,
            findings_json: Some(r#"["lint"]"#.to_owned()),
        }
    }

    #[tokio::test]
    async fn failure_jump_is_atomic_and_counts_once() {
        let (_dir, store, feature_id) = running_feature().await;
        let err = store
            .record_step_failure_rollback_after_step_write(
                failed_step(&feature_id),
                StepFailureAction::Jump { expected_count: 0 },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::InvalidData(_)));
        assert!(
            store
                .get_feature_step(&feature_id, "checks", 1)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .get_step_cycles(&feature_id)
                .await
                .unwrap()
                .get("checks")
                .copied(),
            None
        );

        let first = store
            .record_step_failure(
                failed_step(&feature_id),
                StepFailureAction::Jump { expected_count: 0 },
                None,
            )
            .await
            .unwrap();
        assert!(first.decision_applied);
        assert_eq!(first.cycle_count, 1);
        assert_eq!(first.step.status, StepStatus::Failed);
        assert_eq!(first.feature.status, FeatureStatus::Running.as_str());

        let second = store
            .record_step_failure(
                failed_step(&feature_id),
                StepFailureAction::Jump { expected_count: 0 },
                None,
            )
            .await
            .unwrap();
        assert!(!second.decision_applied);
        assert_eq!(second.cycle_count, 1);
    }

    #[tokio::test]
    async fn failure_block_persists_task_once_and_rolls_back_together() {
        let (_dir, store, feature_id) = running_feature().await;
        let err = store
            .record_step_failure_rollback_after_step_write(
                failed_step(&feature_id),
                StepFailureAction::Block {
                    reason: "limit".to_owned(),
                    logical_key: "technical:checks".to_owned(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::InvalidData(_)));
        assert_eq!(
            store.get_feature(&feature_id).await.unwrap().status,
            "running"
        );
        assert!(
            store
                .list_inbox(crate::InboxFilter {
                    workspace_id: None,
                    feature_id: Some(feature_id.clone()),
                })
                .await
                .unwrap()
                .is_empty()
        );

        let receipt = store
            .record_step_failure(
                failed_step(&feature_id),
                StepFailureAction::Block {
                    reason: "limit".to_owned(),
                    logical_key: "technical:checks".to_owned(),
                },
                None,
            )
            .await
            .unwrap();
        assert!(receipt.decision_applied);
        assert_eq!(receipt.feature.status, "blocked");
        let task_id = receipt.technical_task.unwrap().id;
        let again = store
            .record_step_failure(
                failed_step(&feature_id),
                StepFailureAction::Block {
                    reason: "limit again".to_owned(),
                    logical_key: "technical:checks".to_owned(),
                },
                None,
            )
            .await
            .unwrap();
        assert!(!again.decision_applied);
        assert_eq!(again.technical_task.unwrap().id, task_id);
        assert_eq!(
            store
                .list_inbox(crate::InboxFilter {
                    workspace_id: None,
                    feature_id: Some(feature_id),
                })
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
