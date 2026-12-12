//! Isolated per-feature workflow runner task: executes workflow steps over
//! persisted SQLite checkpoints with zero shared mutable state across features.

use std::path::PathBuf;

use agents::{
    AgentEvent, AgentRequestDecision, AgentRequestKind, AgentRequestResponse, PermissionMode,
    SessionRequest, TurnInput,
};
use git::{CommitOutcome, Delivery, DeliveryError, GitCli, PrRef, WorktreeInfo, WorktreeManager};
use kern_core::{EnvPolicy, FeatureCommand, HumanTaskKind, HumanTaskOption, HumanTaskStatus};
use protocol::{FeatureEventKind, FeatureEventParams};
use serde_json::{Value, json};
use store::{
    BeginRepoTurn, NewHumanTask, RepoTurnUpdate, Repository, StepFailureAction, StepStatus,
    UpsertFeatureDelivery, UpsertFeatureStep, UpsertFeatureWorktree, WorktreeState,
};
use tokio::sync::mpsc;

use crate::builtin_templates::builtin_prompt_for;
use crate::checkout_guard::{
    clear_persisted_baselines, ensure_persisted_baselines, format_outside_writes_reason,
    verify_against_baselines,
};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::{CrashPoint, FeatureNotification};
use crate::feature_summary::{
    block_feature_with_keyed_technical_task, block_feature_with_technical_task,
    delivery_proposal_json, feature_to_summary, task_record_to_protocol,
};
use crate::review_flow::DeliveryFailure;
use crate::review_model::{
    UsageAccumulator, finding_responses_correction, finding_responses_schema,
    read_finding_responses,
};
use crate::step_planner::{
    ExecutionCursorView, PlannerDecision, RepoTurnDisposition, delivery_revision_of,
    newest_records, plan_after_failure, plan_execution_cursor, plan_next_step,
    repo_turn_disposition,
};
use crate::workflow_model::{
    AgentDef, AgentPermission, ApprovalKind, Deliverable, KernStepKind, Step, StepKind, Workflow,
};

/// Extra turns one Developer turn may get to read Kern's command results.
const MAX_KERN_FOLLOW_UPS: u32 = 5;

/// Text the adapters put in `TurnFailed` when the answer does not match the schema.
const SCHEMA_REJECTION: &str = "structured output failed schema validation";

#[derive(Debug)]
pub(crate) enum RunnerCommand {
    /// Wakes a wait. The runner reloads the task from SQLite.
    TaskResolved {
        #[allow(dead_code)]
        task_id: String,
    },
    Pause,
    Resume,
    Cancel,
}

pub(crate) enum InternalStepOutcome {
    Passed {
        output: Option<Value>,
    },
    Failed {
        findings: Vec<String>,
    },
    Blocked {
        reason: String,
    },
    /// No model of the agent, nor any other installed provider, could start:
    /// blocked under its own key so Kern can try it again by itself.
    StartBlocked {
        reason: String,
    },
    Crashed,
    Paused,
    Cancelled,
    /// The step left a cursor. Do not mark it done and do not increment cycles.
    Rewind,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RunScope {
    pub execution_key: String,
    pub force_read_only: bool,
    pub fresh_session: bool,
    pub prompts_by_repo: std::collections::BTreeMap<String, String>,
    pub output_schema: Option<Value>,
    pub agent_override: Option<String>,
    pub require_reproduction: bool,
    pub validate_responses: bool,
    pub delivery_revision: u32,
}

pub(crate) async fn run_feature_loop(
    shared: EngineShared,
    feature_id: String,
    mut cmd_rx: mpsc::Receiver<RunnerCommand>,
) {
    if let Err(err) = run_feature_loop_inner(&shared, &feature_id, &mut cmd_rx).await {
        tracing::error!(feature_id = %feature_id, error = %err, "feature runner terminated with error");
        let _ = block_feature_with_technical_task(
            &shared,
            &feature_id,
            "engine",
            &format!("Error interno del ejecutor: {err}"),
        )
        .await;
    } else if shared.crash_hook.is_none() {
        // Crash tests stop the runner on purpose and leave the task as is.
        interrupt_if_left_running(&shared, &feature_id).await;
    }
    drop(cmd_rx);
}

/// A runner that ends leaves its task finished, blocked, paused or waiting
/// for an answer (which brings a runner back). One left `running` would show
/// as working with nothing behind it: it is interrupted, so the user sees
/// it stopped and can resume it.
async fn interrupt_if_left_running(shared: &EngineShared, feature_id: &str) {
    let Ok(feature) = shared.store.get_feature(feature_id).await else {
        return;
    };
    // A planned task that has not started waits for the scheduler, not for
    // this runner.
    if feature.status != "running" || feature.workflow_started_at.is_none() {
        return;
    }
    match shared
        .store
        .apply_feature_command(
            feature_id,
            FeatureCommand::Interrupt {
                reason: crate::feature_summary::RUNNER_GONE_REASON.to_owned(),
            },
            Some(&shared.redactor),
        )
        .await
    {
        Ok(receipt) => {
            shared
                .events
                .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                    &receipt.feature,
                )))
        }
        Err(err) => tracing::warn!(
            feature_id = %feature_id,
            error = %shared.redactor.redact(&err.to_string()),
            "could not interrupt a task its runner left running"
        ),
    }
}

async fn run_feature_loop_inner(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<(), EngineError> {
    loop {
        let feature = shared.store.get_feature(feature_id).await?;
        match feature.status.as_str() {
            "completed" | "failed" | "cancelled" | "blocked" => return Ok(()),
            "paused" => match wait_until_resumed(cmd_rx).await {
                WaitResume::Resumed => continue,
                WaitResume::Cancelled => return Ok(()),
            },
            _ => {}
        }

        // Every task starts with its brief approved: confirming the plan approved it.
        // An unapproved brief, or a task still on a Setter step, comes from the
        // Setter, which Kern no longer runs.
        let brief = shared.store.get_feature_brief(feature_id, None).await?;
        let from_setter = match &brief {
            Some(brief) => brief.approved_at.is_none(),
            None => crate::workflow_model::is_setter_step(feature.current_step.as_deref()),
        };
        if from_setter {
            block_feature_with_technical_task(
                shared,
                feature_id,
                "engine",
                crate::workflow_model::LEGACY_SETTER_REASON,
            )
            .await?;
            return Ok(());
        }

        // A task of a plan waits in "Por hacer" until it is started. A task without
        // a brief is not run by the engine at all.
        let wf_record = shared.store.get_feature_workflow(feature_id).await?;
        let Some(wf_rec) =
            wf_record.filter(|_| brief.is_some() && feature.workflow_started_at.is_some())
        else {
            let Some(cmd) = cmd_rx.recv().await else {
                return Ok(());
            };
            if matches!(cmd, RunnerCommand::Cancel) {
                return Ok(());
            }
            continue;
        };
        let Some(workflow) = crate::workflow_model::stored_workflow(&wf_rec.model_json) else {
            block_feature_with_technical_task(
                shared,
                feature_id,
                "engine",
                crate::workflow_model::LEGACY_WORKFLOW_REASON,
            )
            .await?;
            return Ok(());
        };

        if !crate::review_flow::resume_pr_reconciliations(shared, feature_id, cmd_rx).await? {
            return Ok(());
        }
        let steps_state = shared.store.list_feature_steps(feature_id).await?;
        let cycles = shared.store.get_step_cycles(feature_id).await?;
        let stored_cursor = shared.store.get_execution_cursor(feature_id).await?;
        let active_cursor = stored_cursor.filter(|cursor| cursor.status == "active");
        if let Some(cursor) = &active_cursor {
            if cursor.kind == "delivery_revision" {
                crate::review_flow::prepare_reopened_delivery(shared, feature_id, cursor.revision)
                    .await?;
            }
            match crate::review_flow::apply_delivery_failure(
                shared,
                feature_id,
                &workflow,
                cursor,
                &steps_state,
            )
            .await?
            {
                DeliveryFailure::None => {}
                DeliveryFailure::Retried => continue,
                DeliveryFailure::Blocked => return Ok(()),
            }
        }
        let run_key = active_cursor
            .as_ref()
            .map(|cursor| cursor.execution_key.clone())
            .unwrap_or_default();
        let decision = if let Some(cursor) = &active_cursor {
            plan_execution_cursor(
                &workflow,
                &steps_state,
                &ExecutionCursorView {
                    execution_key: cursor.execution_key.clone(),
                    resume_step_index: usize::try_from(cursor.resume_step_index).unwrap_or(0),
                    end_step_index: usize::try_from(cursor.end_step_index).unwrap_or(0),
                    visible_cycle: cursor.visible_cycle,
                },
            )
        } else {
            plan_next_step(&workflow, &steps_state, &cycles)
        };

        match decision {
            PlannerDecision::Complete => {
                if !shared
                    .store
                    .list_pending_pr_reconciliations(feature_id)
                    .await?
                    .is_empty()
                {
                    return Ok(());
                }
                let latest = shared.store.get_feature(feature_id).await?;
                if latest.status == "running" {
                    let receipt = shared
                        .store
                        .apply_feature_command(
                            feature_id,
                            FeatureCommand::Complete,
                            Some(&shared.redactor),
                        )
                        .await?;
                    shared
                        .events
                        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                            &receipt.feature,
                        )));
                    crate::worktree_cleanup::clean_completed(shared, feature_id).await;
                    // The last task of a backlog opens the pull requests of its stage;
                    // a task delivered on its own already opened its own.
                    if let Ok(Some(cover)) = crate::backlog_run::cover_of(shared, feature_id).await
                        && !cover.per_task()
                    {
                        let shared = shared.clone();
                        tokio::spawn(async move {
                            crate::stage_delivery::open_prs_when_ready(&shared, &cover.thread_id)
                                .await;
                        });
                    }
                }
                return Ok(());
            }
            PlannerDecision::Block { step_id, reason } => {
                block_feature_with_technical_task(shared, feature_id, &step_id, &reason).await?;
                return Ok(());
            }
            PlannerDecision::CursorFinished => {
                if let Some(cursor) = active_cursor.as_ref() {
                    crate::review_flow::finish_execution_cursor(
                        shared, feature_id, &workflow, cursor, cmd_rx,
                    )
                    .await?;
                    continue;
                }
                block_feature_with_technical_task(
                    shared,
                    feature_id,
                    "engine",
                    "El planificador principal no usa cursores de ejecución.",
                )
                .await?;
                return Ok(());
            }
            PlannerDecision::RunStep {
                step_index,
                step_id,
                cycle,
            } => {
                if let Some(halt) = persisted_halt(shared, feature_id).await? {
                    match halt {
                        InternalStepOutcome::Paused => continue,
                        _ => return Ok(()),
                    }
                }
                let Some(step) = workflow.steps.get(step_index).cloned() else {
                    return Ok(());
                };

                let deliverable = match &step.kind {
                    StepKind::Agent { agent_id } => {
                        workflow.find_agent(agent_id).map(|agent| agent.deliverable)
                    }
                    _ => None,
                };
                let needs_dependencies = deliverable == Some(Deliverable::Code);
                match crate::setup_flow::prepare_before_step(
                    shared,
                    feature_id,
                    &step_id,
                    deliverable,
                    needs_dependencies,
                    cmd_rx,
                )
                .await?
                {
                    crate::setup_flow::SetupGate::Continue => {}
                    crate::setup_flow::SetupGate::Paused => continue,
                    crate::setup_flow::SetupGate::Stop => return Ok(()),
                }

                // Record step running and advance feature current_step when running.
                let step_idx_i64 = i64::try_from(step_index).unwrap_or(0);
                let current_feature = shared.store.get_feature(feature_id).await?;
                let advance_cmd = if current_feature.status == "running"
                    && current_feature.current_step.as_deref() != Some(step_id.as_str())
                {
                    Some(FeatureCommand::AdvanceStep {
                        step: step_id.clone(),
                    })
                } else {
                    None
                };

                let (_, transition_receipt) = shared
                    .store
                    .checkpoint_step_with_command(
                        UpsertFeatureStep {
                            feature_id: feature_id.to_owned(),
                            step_index: step_idx_i64,
                            step_id: step_id.clone(),
                            cycle,
                            execution_key: run_key.clone(),
                            status: StepStatus::Running,
                            output_json: None,
                            findings_json: None,
                        },
                        advance_cmd,
                        Some(&shared.redactor),
                    )
                    .await?;

                if let Some(receipt) = transition_receipt {
                    shared
                        .events
                        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                            &receipt.feature,
                        )));
                }

                emit_feature_event(
                    shared,
                    feature_id,
                    FeatureEventKind::StepStarted,
                    json!({ "stepId": step_id, "cycle": cycle }),
                )
                .await?;

                let cursor_kind = active_cursor
                    .as_ref()
                    .map(|cursor| cursor.kind.as_str())
                    .unwrap_or("");
                let is_cursor_resume = active_cursor.as_ref().is_some_and(|cursor| {
                    usize::try_from(cursor.resume_step_index).ok() == Some(step_index)
                });
                let rescue_agent = active_cursor.as_ref().and_then(|cursor| {
                    (cursor.kind == "repair_rescue" && is_cursor_resume)
                        .then(|| cursor.agent_id.clone())
                });
                let repair_turn = (cursor_kind == "repair_focused"
                    || cursor_kind == "repair_rescue")
                    && is_cursor_resume;
                let delivery_revision = active_cursor
                    .as_ref()
                    .filter(|cursor| cursor.kind == "delivery_revision")
                    .map(|cursor| cursor.revision)
                    .unwrap_or(0);
                let scope = RunScope {
                    execution_key: run_key.clone(),
                    agent_override: rescue_agent,
                    fresh_session: repair_turn || (is_cursor_resume && delivery_revision > 0),
                    require_reproduction: cursor_kind == "repair_focused" && is_cursor_resume,
                    validate_responses: repair_turn,
                    delivery_revision,
                    ..RunScope::default()
                };
                // A task of a confirmed backlog skips what the confirmation covers.
                let cover = crate::backlog_run::cover_of(shared, feature_id).await?;
                let covered = match &cover {
                    Some(cover) => {
                        crate::backlog_run::covered_step(
                            shared, feature_id, cover, &workflow, &step, cycle, &run_key, cmd_rx,
                        )
                        .await?
                    }
                    None => None,
                };
                let outcome = match &step.kind {
                    _ if let Some(outcome) = covered => outcome,
                    StepKind::Agent { agent_id } if workflow.is_review_step(&step) => {
                        crate::review_flow::execute_review_step(
                            shared,
                            feature_id,
                            &workflow,
                            &step,
                            step_idx_i64,
                            agent_id,
                            cycle,
                            &scope,
                            cmd_rx,
                        )
                        .await?
                    }
                    StepKind::Agent { agent_id } => {
                        execute_agent_step(
                            shared,
                            feature_id,
                            &workflow,
                            &step,
                            step_idx_i64,
                            agent_id,
                            cycle,
                            &scope,
                            cmd_rx,
                        )
                        .await?
                    }
                    StepKind::Approval {
                        approval,
                        title,
                        instructions,
                    } => {
                        execute_approval_step(
                            shared,
                            feature_id,
                            &workflow,
                            &step,
                            *approval,
                            title.as_deref(),
                            instructions.as_deref(),
                            cycle,
                            &run_key,
                            cmd_rx,
                        )
                        .await?
                    }
                    StepKind::Kern { kern } => {
                        execute_kern_step(
                            shared, feature_id, &workflow, &step, *kern, cycle, &run_key, cmd_rx,
                        )
                        .await?
                    }
                };

                match outcome {
                    InternalStepOutcome::Passed { output } => {
                        let covered_version = output
                            .as_ref()
                            .and_then(|value| value.get("coveredByBacklog"))
                            .cloned();
                        let output_json = output
                            .map(|v| serde_json::to_string(&shared.redactor.redact_json(&v)))
                            .transpose()?;
                        shared
                            .store
                            .upsert_feature_step(UpsertFeatureStep {
                                feature_id: feature_id.to_owned(),
                                step_index: step_idx_i64,
                                step_id: step_id.clone(),
                                cycle,
                                execution_key: run_key.clone(),
                                status: StepStatus::Done,
                                output_json,
                                findings_json: None,
                            })
                            .await?;
                        clear_persisted_baselines(shared, feature_id, &step_id, cycle).await?;
                        let mut finished = json!({ "stepId": step_id, "cycle": cycle });
                        if let Some(version) = covered_version {
                            finished["coveredByBacklog"] = json!(version);
                        }
                        emit_feature_event(
                            shared,
                            feature_id,
                            FeatureEventKind::StepFinished,
                            finished,
                        )
                        .await?;
                        if !run_key.is_empty()
                            && active_cursor.as_ref().is_some_and(|cursor| {
                                cursor.kind.starts_with("repair_")
                                    && usize::try_from(cursor.end_step_index).ok()
                                        == Some(step_index)
                            })
                            && shared.should_crash(&CrashPoint::AfterRepairAttemptCheckpoint {
                                execution_key: run_key.clone(),
                            })
                        {
                            return Ok(());
                        }
                    }
                    InternalStepOutcome::Rewind => {}
                    InternalStepOutcome::Failed { findings } if !run_key.is_empty() => {
                        let redacted_findings: Vec<String> =
                            findings.iter().map(|f| shared.redactor.redact(f)).collect();
                        let findings_json = serde_json::to_string(&redacted_findings)?;
                        shared
                            .store
                            .upsert_feature_step(UpsertFeatureStep {
                                feature_id: feature_id.to_owned(),
                                step_index: step_idx_i64,
                                step_id: step_id.clone(),
                                cycle,
                                execution_key: run_key.clone(),
                                status: StepStatus::Failed,
                                output_json: None,
                                findings_json: Some(findings_json),
                            })
                            .await?;
                        clear_persisted_baselines(shared, feature_id, &step_id, cycle).await?;
                        emit_feature_event(
                            shared,
                            feature_id,
                            FeatureEventKind::StepFailed,
                            json!({
                                "stepId": step_id,
                                "cycle": cycle,
                                "execution": run_key,
                                "findings": redacted_findings
                            }),
                        )
                        .await?;
                        // The next loop turn reads this row: an attempt goes on to its
                        // review and a delivery revision applies the step's failure rule.
                    }
                    InternalStepOutcome::Failed { findings } => {
                        if shared.should_crash(&CrashPoint::BeforeFailureDecision {
                            step_id: step_id.clone(),
                            cycle,
                        }) {
                            return Ok(());
                        }
                        let redacted_findings: Vec<String> =
                            findings.iter().map(|f| shared.redactor.redact(f)).collect();
                        let findings_json = serde_json::to_string(&redacted_findings)?;
                        let latest_cycles = shared.store.get_step_cycles(feature_id).await?;
                        let expected_count = latest_cycles.get(&step_id).copied().unwrap_or(0);
                        let decision = plan_after_failure(
                            &workflow,
                            step_index,
                            &latest_cycles,
                            &redacted_findings,
                        );
                        let action = match &decision {
                            PlannerDecision::Block { reason, .. } => StepFailureAction::Block {
                                reason: reason.clone(),
                                logical_key: format!("technical:{step_id}"),
                            },
                            PlannerDecision::RunStep { .. }
                            | PlannerDecision::Complete
                            | PlannerDecision::CursorFinished => {
                                StepFailureAction::Jump { expected_count }
                            }
                        };
                        let failed_step = UpsertFeatureStep {
                            feature_id: feature_id.to_owned(),
                            step_index: step_idx_i64,
                            step_id: step_id.clone(),
                            cycle,
                            execution_key: String::new(),
                            status: StepStatus::Failed,
                            output_json: None,
                            findings_json: Some(findings_json),
                        };
                        let receipt = shared
                            .store
                            .record_step_failure(failed_step, action, Some(&shared.redactor))
                            .await?;
                        emit_feature_event(
                            shared,
                            feature_id,
                            FeatureEventKind::StepFailed,
                            json!({
                                "stepId": step_id,
                                "cycle": cycle,
                                "findings": redacted_findings
                            }),
                        )
                        .await?;
                        clear_persisted_baselines(shared, feature_id, &step_id, cycle).await?;
                        if shared.should_crash(&CrashPoint::AfterFailureDecision {
                            step_id: step_id.clone(),
                            cycle,
                        }) {
                            return Ok(());
                        }
                        if matches!(decision, PlannerDecision::Block { .. }) {
                            shared.events.publish(FeatureNotification::FeatureUpdated(
                                feature_to_summary(&receipt.feature),
                            ));
                            if receipt.decision_applied
                                && let Some(task) = receipt.technical_task
                            {
                                shared.events.publish(FeatureNotification::TaskCreated(
                                    task_record_to_protocol(task),
                                ));
                            }
                            return Ok(());
                        }
                    }
                    InternalStepOutcome::Blocked { reason } => {
                        block_feature_with_technical_task(shared, feature_id, &step_id, &reason)
                            .await?;
                        return Ok(());
                    }
                    InternalStepOutcome::StartBlocked { reason } => {
                        let key = format!("{}:{step_id}", crate::start_heal::START_BLOCK_KEY);
                        block_feature_with_keyed_technical_task(
                            shared, feature_id, &step_id, &key, &reason,
                        )
                        .await?;
                        return Ok(());
                    }
                    InternalStepOutcome::Crashed => return Ok(()),
                    InternalStepOutcome::Paused => continue,
                    InternalStepOutcome::Cancelled => return Ok(()),
                }
            }
        }
    }
}

enum WaitResume {
    Resumed,
    Cancelled,
}

async fn wait_until_resumed(cmd_rx: &mut mpsc::Receiver<RunnerCommand>) -> WaitResume {
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            RunnerCommand::Resume => return WaitResume::Resumed,
            RunnerCommand::Cancel => return WaitResume::Cancelled,
            _ => {}
        }
    }
    WaitResume::Cancelled
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_agent_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    step_index: i64,
    agent_id: &str,
    cycle: u32,
    scope: &RunScope,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let agent_id = scope.agent_override.as_deref().unwrap_or(agent_id);
    let execution_key = scope.execution_key.clone();
    let Some(agent_def) = workflow.find_agent(agent_id) else {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!("Agente '{agent_id}' no encontrado en el workflow."),
        });
    };

    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let git_cli = GitCli::new(shared.git_config.clone());

    // Persist or reload the pre-step checkout baseline for every workspace repo (AC-2).
    // Checking immediately on entry guarantees pauses or crashes mid-turn cannot bypass
    // the checkout guard on resume/restart.
    let baselines =
        ensure_persisted_baselines(shared, feature_id, &step.id, cycle, &ws.repositories).await?;
    let pre_existing_changes = verify_against_baselines(&git_cli, &baselines).await;
    if !pre_existing_changes.is_empty() {
        return Ok(InternalStepOutcome::Blocked {
            reason: format_outside_writes_reason(&pre_existing_changes),
        });
    }

    // Idempotent checkpoint recovery (AC-10): if the turn ALREADY completed before a crash
    // and persisted its `output_json` on the running step record, do NOT re-send it to the provider!
    // Older databases stored that aggregate before per-repo rows existed.
    if execution_key.is_empty() {
        let _ = shared
            .store
            .materialize_legacy_repo_turns(feature_id, &step.id, cycle)
            .await?;
    }
    let write = agent_def.permissions == AgentPermission::Write && !scope.force_read_only;
    let is_repair_target = write
        && (scope.validate_responses
            || ((execution_key.is_empty()
                || scope.delivery_revision > 0
                || execution_key.ends_with(":focused"))
                && workflow.is_review_repair_step(step)));

    if let Some(existing_step) = shared
        .store
        .get_feature_step_scoped(feature_id, &step.id, cycle, &execution_key)
        .await?
        && existing_step.status == StepStatus::Running
        && let Some(saved_output) = existing_step.output_json
    {
        let parsed: Value = serde_json::from_str(&saved_output).unwrap_or(Value::Null);
        return crate::review_flow::finish_agent_output(
            shared,
            feature_id,
            &step.id,
            cycle,
            &execution_key,
            !is_repair_target,
            scope.require_reproduction,
            parsed,
        )
        .await;
    }

    if shared.providers.get(&agent_def.provider).is_none() {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!("Provider '{}' no registrado en kernd.", agent_def.provider),
        });
    }

    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;

    // Resolve repos for this agent.
    let target_repos = select_agent_repos(agent_def, &ws.repositories, &worktrees);
    if scope.force_read_only
        && target_repos.iter().any(|(repo, worktree)| {
            worktree.is_none() || !scope.prompts_by_repo.contains_key(&repo.id)
        })
    {
        return Ok(InternalStepOutcome::Failed {
            findings: vec![
                "El Reviewer requiere un worktree activo y un diff por repositorio.".to_owned(),
            ],
        });
    }
    if target_repos.is_empty() {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!(
                "No hay repositorios asignados para el agente '{}'.",
                agent_def.id
            ),
        });
    }

    let brief_json = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .map(|b| b.brief_json)
        .unwrap_or_default();
    let previous_steps = shared.store.list_feature_steps(feature_id).await?;
    let latest_findings = collect_latest_findings(&previous_steps);

    let wt_manager = WorktreeManager::with_cli(git_cli.clone());
    let mut repo_outputs = Vec::new();
    let last_repo_id = target_repos.last().map(|(repo, _)| repo.id.clone());

    for (repo, wt_opt) in target_repos {
        let custom = scope.prompts_by_repo.get(&repo.id).cloned();
        let repair = if custom.is_none() && is_repair_target {
            crate::review_flow::repair_prompt_for_repo(
                shared,
                feature_id,
                workflow,
                &previous_steps,
                &repo.id,
                scope.require_reproduction,
                &execution_key,
            )
            .await?
        } else {
            None
        };
        // After a review that fixes small things, each remaining finding is its own task.
        let finding_tasks = if repair.is_some()
            && agent_def.deliverable == Deliverable::Code
            && !scope.require_reproduction
        {
            crate::review_flow::finding_tasks_for_repo(
                shared,
                feature_id,
                workflow,
                step,
                &previous_steps,
                &repo.id,
                &execution_key,
            )
            .await?
        } else {
            None
        };
        // Finding and prompt of each fix task, by task id.
        let mut fix_work = std::collections::HashMap::new();
        let fix_state = match finding_tasks {
            Some(items) => Some(
                crate::task_flow::add_finding_tasks(
                    shared,
                    feature_id,
                    &step.id,
                    &repo.id,
                    &format!("review:{cycle}:{execution_key}"),
                    items,
                    &mut fix_work,
                )
                .await?,
            ),
            None => None,
        };
        // A Developer works through the tasks of the plan, one session each, until none is left.
        let tasks_state = if agent_def.deliverable == Deliverable::Code
            && write
            && repair.is_none()
            && custom.is_none()
            && execution_key.is_empty()
            && scope.delivery_revision == 0
        {
            crate::task_flow::load_repo_tasks(shared, feature_id, &step.id, &repo)
                .await?
                .filter(crate::task_flow::RepoTasks::has_open_work)
        } else {
            fix_state
        };
        if agent_def.deliverable == Deliverable::Code
            && repair.is_none()
            && tasks_state.is_none()
            && ((execution_key.is_empty()
                && cycle > 1
                && !latest_findings.is_empty()
                && filter_findings_for_repo(&latest_findings, &repo, &ws.repositories).is_empty())
                // A focused attempt only repairs repositories with open findings.
                || (execution_key.ends_with(":focused") && is_repair_target))
        {
            let turn = shared
                .store
                .ensure_repo_turn(BeginRepoTurn {
                    feature_id: feature_id.to_owned(),
                    step_id: step.id.clone(),
                    cycle,
                    execution_key: execution_key.clone(),
                    repo_id: repo.id.clone(),
                    repo_name: repo.name.clone(),
                    agent_id: agent_def.id.clone(),
                    permission: "write".to_owned(),
                    prompt_text: "skipped: el fallo no corresponde a este repositorio".to_owned(),
                })
                .await?;
            if turn.status != store::RepoTurnStatus::Done {
                shared
                    .store
                    .update_repo_turn(
                        feature_id,
                        &step.id,
                        cycle,
                        &execution_key,
                        &repo.id,
                        RepoTurnUpdate::Done {
                            output_json: "{\"skipped\":true}".to_owned(),
                        },
                    )
                    .await?;
            }
            repo_outputs.push(json!({
                "repoId": repo.id,
                "repoName": repo.name,
                "skipped": true
            }));
            continue;
        }
        let (working_dir, writable_roots, perm_mode) = if write {
            let Some(wt) = wt_opt.as_ref() else {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format!(
                        "El agente de escritura '{}' requiere un worktree activo para '{}'.",
                        agent_def.id, repo.name
                    ),
                });
            };
            let wt_path = PathBuf::from(&wt.path);
            (
                wt_path.clone(),
                vec![wt_path],
                PermissionMode::WorkspaceWrite,
            )
        } else {
            let dir = wt_opt
                .as_ref()
                .map(|w| PathBuf::from(&w.path))
                .unwrap_or_else(|| PathBuf::from(&repo.path));
            (dir, Vec::new(), PermissionMode::ReadOnly)
        };

        let access = if write { "you work here" } else { "read only" };
        let instructions = format!(
            "{}{}",
            build_agent_instructions(agent_def, &step.rules),
            shared.redactor.redact(
                &agents::repo_context(&[crate::repo_brief(
                    &repo,
                    working_dir.clone(),
                    Some(access),
                )])
                .await
            )
        );
        let plan_for_prompt = if agent_def.deliverable == Deliverable::Code {
            repo_plan_text(shared, feature_id, &repo).await?
        } else {
            None
        };
        let repo_findings = filter_findings_for_repo(&latest_findings, &repo, &ws.repositories);
        let plan_changes = if agent_def.deliverable == Deliverable::Plan {
            plan_changes_text(shared, feature_id).await?
        } else {
            None
        };
        let (repair_prompt, repair_ids) = match repair {
            Some(turn) => (Some(turn.prompt), turn.finding_ids),
            None => (None, Vec::new()),
        };
        let output_schema = if repair_ids.is_empty() {
            scope.output_schema.clone()
        } else {
            Some(finding_responses_schema(scope.require_reproduction))
        };
        let mut prompt = custom.or(repair_prompt).unwrap_or_else(|| {
            build_agent_turn_prompt(
                &feature,
                agent_def,
                &repo,
                &brief_json,
                &previous_steps,
                &repo_findings,
                cycle,
                plan_for_prompt.as_deref(),
            )
        });
        if let Some(changes) = &plan_changes {
            prompt.push_str(changes);
        }
        if write {
            // Nothing a writer reads may point it at the user's checkout.
            let checkouts: Vec<&std::path::Path> = ws
                .repositories
                .iter()
                .map(|item| std::path::Path::new(item.path.as_str()))
                .collect();
            prompt = crate::worktree_paths::keep_to_worktree(&prompt, &checkouts, &working_dir);
            prompt.push_str(&crate::worktree_paths::worktree_notice(&working_dir));
        }
        if write
            && scope.delivery_revision > 0
            && let Some(revision_note) = crate::review_flow::delivery_revision_prompt_for_repo(
                shared,
                feature_id,
                scope.delivery_revision,
            )
            .await?
        {
            prompt.push_str("\n\n");
            prompt.push_str(&revision_note);
        }
        if agent_def.deliverable == Deliverable::Plan {
            for other in ws.repositories.iter().filter(|item| item.id != repo.id) {
                prompt.push_str(&format!("\n\n# Checks de `{}`\n", other.name));
                push_repo_commands(&mut prompt, other);
            }
            prompt.push_str("\n\n# Pasos que pueden consumir setup (`consumerStep`)\n");
            for id in later_step_ids(workflow, step_index) {
                prompt.push_str(&format!("- `{id}`\n"));
            }
        }
        let is_developer = agent_def.deliverable == Deliverable::Code && write;
        let turn = shared
            .store
            .ensure_repo_turn(BeginRepoTurn {
                feature_id: feature_id.to_owned(),
                step_id: step.id.clone(),
                cycle,
                execution_key: execution_key.clone(),
                repo_id: repo.id.clone(),
                repo_name: repo.name.clone(),
                agent_id: agent_def.id.clone(),
                permission: if write {
                    "write".to_owned()
                } else {
                    "read".to_owned()
                },
                prompt_text: prompt.clone(),
            })
            .await?;
        let disposition = match &tasks_state {
            Some(tasks) => crate::plan_tasks::tasked_turn_disposition(
                Some(turn.status),
                tasks.task_in_flight(),
            ),
            None => repo_turn_disposition(Some(turn.status), write),
        };
        // A paused write turn is `pending` again, but its worktree may hold part of its work.
        let disposition = match disposition {
            RepoTurnDisposition::Start if write && turn.interrupted => {
                RepoTurnDisposition::Recover { counted: false }
            }
            other => other,
        };
        let recovered_turn = matches!(disposition, RepoTurnDisposition::Recover { .. });
        match disposition {
            RepoTurnDisposition::Reuse => {
                let parsed = turn
                    .output_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or(Value::Null);
                repo_outputs.push(parsed);
                continue;
            }
            RepoTurnDisposition::Failed => {
                let findings = turn
                    .findings_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
                    .unwrap_or_else(|| {
                        vec![format!(
                            "El turno de '{}' en el paso '{}' falló.",
                            repo.name, step.id
                        )]
                    });
                return Ok(InternalStepOutcome::Failed { findings });
            }
            RepoTurnDisposition::Recover { counted } => {
                let recovery = crate::turn_recovery::begin_turn_recovery(
                    shared,
                    store::RepoTurnRef {
                        feature_id,
                        step_id: &step.id,
                        cycle,
                        execution_key: &execution_key,
                        repo_id: &repo.id,
                    },
                    &repo,
                    counted,
                )
                .await?;
                if matches!(recovery, crate::turn_recovery::RecoveryStart::Blocked) {
                    return Ok(InternalStepOutcome::Cancelled);
                }
                if let Some(halt) = persisted_halt(shared, feature_id).await? {
                    return Ok(halt);
                }
            }
            RepoTurnDisposition::Start => {
                if let Some(halt) = persisted_halt(shared, feature_id).await? {
                    return Ok(halt);
                }
            }
        }

        let tasked = tasks_state.is_some();
        if recovered_turn && !tasked {
            prompt.push_str("\n\n");
            prompt.push_str(crate::turn_recovery::INTERRUPTED_NOTICE);
        }
        let (task_plan_text, planned_tasks, mut task_rows) = match tasks_state {
            Some(state) => (state.plan_text, state.tasks, state.rows),
            None => (None, Vec::new(), Vec::new()),
        };
        let mut units: std::collections::VecDeque<Option<usize>> = if tasked {
            (0..planned_tasks.len()).map(Some).collect()
        } else {
            std::collections::VecDeque::from([None])
        };
        // Why the unit at the front runs again: a usage limit or a failed attempt.
        let mut rerun: Option<crate::task_attempts::UnitRetry> = None;
        let mut used_model = crate::task_models::ModelRef {
            provider: agent_def.provider.clone(),
            model: agent_def.model.clone(),
        };
        let turn_started = std::time::Instant::now();
        let mut step_usage: Option<UsageAccumulator> = None;
        let mut final_text = String::new();
        let mut structured_output: Option<Value> = None;
        let mut task_summaries: Vec<String> = Vec::new();
        // Start of the task at the front, kept across its retries.
        let mut task_started: Option<std::time::Instant> = None;

        while let Some(unit) = units.pop_front() {
            let rerun_now = rerun.take();
            let task = unit.map(|index| &planned_tasks[index]);
            if let Some(index) = unit
                && task_rows[index].status == store::FeatureTaskStatus::Done
            {
                let summary = task_rows[index].summary.clone().unwrap_or_default();
                task_summaries.push(format!("{}: {summary}", planned_tasks[index].title));
                continue;
            }
            // A pause that arrived while the previous task was closing is only in the database.
            if tasked && let Some(halt) = persisted_halt(shared, feature_id).await? {
                return Ok(halt);
            }
            let interrupted_task = unit
                .is_some_and(|index| task_rows[index].status == store::FeatureTaskStatus::Running);
            // Waits while the provider is at its usage limit, holding no slot, and decides
            // the model: a task takes the one of its size unless the user chose another.
            let task_ref = task.map(|task| crate::task_attempts::TaskRef {
                repo_id: &repo.id,
                task_id: &task.id,
                step_id: &step.id,
            });
            let unit_model = match crate::task_attempts::start_unit(
                shared,
                feature_id,
                cmd_rx,
                agent_def,
                task_ref.as_ref(),
            )
            .await?
            {
                Ok(model) => model,
                Err(crate::usage_limits::Halted::Cancelled) => {
                    return Ok(InternalStepOutcome::Cancelled);
                }
                Err(crate::usage_limits::Halted::Paused) if rerun_now.is_some() => {
                    return finish_paused_repo_turn(
                        shared,
                        feature_id,
                        &step.id,
                        cycle,
                        &execution_key,
                        &repo.id,
                        write,
                        &git_cli,
                        &baselines,
                    )
                    .await;
                }
                Err(crate::usage_limits::Halted::Paused) => {
                    return Ok(InternalStepOutcome::Paused);
                }
            };
            let Some(provider) = shared.providers.get(&unit_model.provider) else {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format!("Provider '{}' no registrado en kernd.", unit_model.provider),
                });
            };
            used_model = crate::task_models::ModelRef {
                provider: unit_model.provider.clone(),
                model: unit_model.model.clone(),
            };
            if tasked || recovered_turn || rerun_now.is_some() {
                shared
                    .store
                    .retire_attempt_answers(feature_id, &step.id, &repo.id)
                    .await?;
            }
            // Attempts and delivery runs reuse the cycle, and agents reuse their request ids:
            // an answer or a command result from another run must not be reused. Tasks
            // repeat them too, in every session.
            let task_scope = task.map(|task| format!("task-{}", task.id));
            let run_suffix = match (&task_scope, execution_key.is_empty()) {
                (Some(scope), true) => format!(":{scope}"),
                (Some(scope), false) => format!(":{execution_key}:{scope}"),
                (None, true) => String::new(),
                (None, false) => format!(":{execution_key}"),
            };
            let run_request_id = |request_id: &str| match (&task_scope, execution_key.is_empty()) {
                (Some(scope), true) => format!("{scope}/{request_id}"),
                (Some(scope), false) => format!("{execution_key}/{scope}/{request_id}"),
                (None, true) => request_id.to_owned(),
                (None, false) => format!("{execution_key}/{request_id}"),
            };
            let session_key = match task {
                Some(task) => format!("{}:{}", repo.id, task.id),
                None => repo.id.clone(),
            };
            // A fix task answers for its one finding.
            let fix = task.and_then(|task| fix_work.get(&task.id));
            let (repair_ids, output_schema) = match fix {
                Some(fix) => (
                    vec![fix.finding_id.clone()],
                    Some(finding_responses_schema(false)),
                ),
                None => (repair_ids.clone(), output_schema.clone()),
            };
            let mut prompt = match task {
                Some(_) if let Some(fix) = fix => {
                    let mut text = format!(
                        "# Feature {} — {}\n\nRepositorio: {}\n\n{}",
                        feature.readable_id, feature.title, repo.name, fix.prompt
                    );
                    push_repo_commands(&mut text, &repo);
                    if interrupted_task {
                        text.push_str("\n\n");
                        text.push_str(crate::turn_recovery::INTERRUPTED_NOTICE);
                    }
                    text
                }
                Some(task) => {
                    let done: Vec<crate::plan_tasks::DoneTask<'_>> = task_rows
                        .iter()
                        .zip(&planned_tasks)
                        .filter(|(row, _)| row.status == store::FeatureTaskStatus::Done)
                        .map(|(row, planned)| crate::plan_tasks::DoneTask {
                            id: &planned.id,
                            title: &planned.title,
                            summary: row.summary.as_deref().unwrap_or_default(),
                        })
                        .collect();
                    let mut commands = String::new();
                    push_repo_commands(&mut commands, &repo);
                    let header = format!(
                        "# Feature {} — {}\n\n{}",
                        feature.readable_id, feature.title, feature.description
                    );
                    crate::plan_tasks::build_task_prompt(&crate::plan_tasks::TaskPrompt {
                        feature_header: &header,
                        repo_name: &repo.name,
                        repo_stack: &repo.stack.to_string(),
                        brief_json: &brief_json,
                        repo_plan: task_plan_text.as_deref(),
                        task,
                        done: &done,
                        commands: &commands,
                        interrupted: interrupted_task,
                    })
                }
                None => prompt.clone(),
            };
            match &rerun_now {
                Some(crate::task_attempts::UnitRetry::Failed { message }) => {
                    prompt.push_str("\n\n");
                    prompt.push_str(&crate::task_attempts::failed_attempt_notice(
                        &shared.redactor.redact(message),
                    ));
                }
                Some(_) if write && !tasked && !recovered_turn => {
                    prompt.push_str("\n\n");
                    prompt.push_str(crate::turn_recovery::INTERRUPTED_NOTICE);
                }
                _ => {}
            }

            let agent_slot = match crate::work_queue::acquire_slot(
                shared,
                crate::work_queue::WorkKind::Agent,
                feature_id,
                cmd_rx,
            )
            .await?
            {
                crate::work_queue::SlotOutcome::Granted(permit) => {
                    crate::work_queue::AgentSlot::held(feature_id, permit)
                }
                crate::work_queue::SlotOutcome::Paused => return Ok(InternalStepOutcome::Paused),
                crate::work_queue::SlotOutcome::Cancelled => {
                    return Ok(InternalStepOutcome::Cancelled);
                }
            };
            shared
                .store
                .update_repo_turn(
                    feature_id,
                    &step.id,
                    cycle,
                    &execution_key,
                    &repo.id,
                    RepoTurnUpdate::Running,
                )
                .await?;
            if task.is_some() {
                task_started.get_or_insert_with(std::time::Instant::now);
            }
            if let (Some(task), Some(index)) = (task, unit) {
                task_rows[index] = crate::task_flow::set_task_status(
                    shared,
                    feature_id,
                    &repo.id,
                    &task.id,
                    store::FeatureTaskUpdate::Running,
                )
                .await?;
            }
            final_text.clear();
            structured_output = None;
            let pause_interrupted = write;

            let session_req = SessionRequest {
                role: agent_def.id.clone(),
                working_dir: working_dir.clone(),
                sandbox_profile: Some(shared.agent_filesystem_profile(
                    &ws.repositories,
                    &working_dir,
                    &writable_roots,
                )?),
                writable_roots: writable_roots.clone(),
                readable_roots: Vec::new(),
                permission_mode: perm_mode,
                env_policy: EnvPolicy::with_allowed(crate::work_queue::PARALLELISM_VARS),
                env_overrides: {
                    let mut overrides = crate::setup_flow::tools_env(&shared.data_dir);
                    overrides.extend(shared.agent_parallelism());
                    overrides
                },
                instructions: instructions.clone(),
                output_schema: output_schema.clone(),
                model: unit_model.model.clone(),
                effort: None,
                timeout: agents::DEFAULT_TURN_TIMEOUT,
                redactor: shared.redactor.clone(),
                skills: Vec::new(),
            };

            let mut task_session = None;
            let mut unit_retry: Option<crate::task_attempts::UnitRetry> = None;
            let turn_outcome: Result<Option<InternalStepOutcome>, EngineError> = async {
            // Review and escalation open a new session, and so does a task or a turn that
            // runs again after an interruption. Other turns resume when the provider can.
            let existing = if scope.fresh_session
                || tasked
                || recovered_turn
                || rerun_now.is_some()
            {
                None
            } else {
                shared
                    .store
                    .get_agent_session(feature_id, &agent_def.id, &session_key)
                    .await?
            };
            let opened = match existing {
                Some(existing)
                    if existing.provider == unit_model.provider && provider.capabilities().resume =>
                {
                    match provider
                        .resume_session(existing.session_id.clone(), session_req.clone())
                        .await
                    {
                        Ok(h) => Ok(h),
                        Err(_) => provider.open_session(session_req.clone()).await,
                    }
                }
                _ => provider.open_session(session_req.clone()).await,
            };
            let session = match opened {
                Ok(session) => session,
                Err(err) => {
                    // A CLI that cannot even start is a problem of its environment,
                    // whatever it answered: the agent goes on with its next model,
                    // or the step stops where it is with what to do about it.
                    let message = shared.redactor.redact(&err.to_string());
                    match crate::task_attempts::judge_failure(
                        shared,
                        feature_id,
                        task_ref.as_ref(),
                        agent_def,
                        &unit_model.provider,
                        agents::ErrorClass::Environment,
                        None,
                    )
                    .await?
                    {
                        crate::task_attempts::FailureVerdict::Wait => {
                            unit_retry = Some(crate::task_attempts::UnitRetry::Limit);
                            return Ok(None);
                        }
                        crate::task_attempts::FailureVerdict::Retry => {
                            unit_retry =
                                Some(crate::task_attempts::UnitRetry::Failed { message });
                            return Ok(None);
                        }
                        crate::task_attempts::FailureVerdict::Fail => {
                            return Ok(Some(InternalStepOutcome::StartBlocked {
                                reason: crate::task_attempts::start_failure_reason(
                                    &agent_def.name,
                                    &unit_model.provider,
                                    &message,
                                ),
                            }));
                        }
                    }
                }
            };

            task_session = Some(session.clone());
            shared
                .store
                .upsert_agent_session(
                    feature_id,
                    &step.id,
                    &agent_def.id,
                    &session_key,
                    &unit_model.provider,
                    &session.id,
                    "open",
                )
                .await?;

            let env_files =
                crate::delegated::resolve_env_files(std::path::Path::new(&repo.path), &repo.env_files);
            let _agent_turn = crate::engine_handle::AgentTurnGuard::start(
                std::sync::Arc::clone(&shared.agent_turns),
                feature_id,
            );

            let mut next_prompt = prompt.clone();
            let mut follow_ups = 0_u32;
            // A repair whose answer cannot be read gets one correction in the same
            // session, because its code changes may be right.
            let mut corrected = false;

            // One pass per provider turn. Kern's answers to delegated commands go back
            // to the Developer as another turn of the same session.
            loop {
                let previous_text = std::mem::take(&mut final_text);
                let previous_output = structured_output.take();
                let mut kern_notes: Vec<String> = Vec::new();
                let mut answered_question = false;
                let mut tool_commands: std::collections::HashMap<String, String> =
                    std::collections::HashMap::new();
                let mut usage = UsageAccumulator::default();
                let mut schema_error: Option<String> = None;
                let mut input = TurnInput::new(next_prompt);
                input.output_schema = output_schema.clone();
                let mut stream = match crate::turn_watch::WatchedTurn::start(
                    shared,
                    feature_id,
                    &step.id,
                    &session_key,
                    std::sync::Arc::clone(&provider),
                    &session,
                    input,
                )
                .await
                {
                    Ok(stream) => stream,
                    Err(err) if corrected => {
                        tracing::warn!(feature_id = %feature_id, error = %err, "correction turn did not start");
                        final_text = previous_text;
                        structured_output = previous_output;
                        break;
                    }
                    Err(err) => return Err(err.into()),
                };
                loop {
                    tokio::select! {
                        maybe_cmd = cmd_rx.recv() => {
                            match maybe_cmd {
                                Some(RunnerCommand::Cancel) | None => {
                                    let _ = provider.interrupt_turn(&session).await;
                                    stream.stop().await;
                                    let _ = provider.close(session).await;
                                    return Ok(Some(InternalStepOutcome::Cancelled));
                                }
                                Some(RunnerCommand::Pause) => {
                                    let _ = provider.interrupt_turn(&session).await;
                                    stream.stop().await;
                                    return finish_paused_repo_turn(
                                        shared,
                                        feature_id,
                                        &step.id,
                                        cycle,
                                        &execution_key,
                                        &repo.id,
                                        pause_interrupted,
                                        &git_cli,
                                        &baselines,
                                    )
                                    .await.map(Some);
                                }
                                Some(RunnerCommand::Resume | RunnerCommand::TaskResolved { .. }) => {}
                            }
                        }
                        maybe_ev = stream.next() => {
                            let Some(item) = maybe_ev else {
                                stream.flush().await;
                                break;
                            };
                            match item {
                                Ok(ev) => {
                                    stream.record(&ev).await;
                                    match ev {
                                        AgentEvent::Request {
                                            request_id,
                                            kind,
                                            title,
                                            details,
                                            payload,
                                        } => {
                                            if let Some(mut command) = crate::delegated::parse_kern_command(&request_id, &payload) {
 command.request_id = run_request_id(&command.request_id);
                                                if !is_developer {
                                                    stream
                                                        .respond(
                                                            AgentRequestResponse {
                                                                request_id,
                                                                decision: AgentRequestDecision::Deny,
                                                                text: Some(
                                                                    "Solo un Developer con permiso de escritura puede delegar comandos a Kern."
                                                                        .to_owned(),
                                                                ),
                                                                payload: Some(json!({
                                                                    "kern": {
                                                                        "handled": true,
                                                                        "status": "denied",
                                                                        "reason": "role_not_allowed"
                                                                    }
                                                                })),
                                                            },
                                                        )
                                                        .await?;
                                                    continue;
                                                }
                                                match crate::delegated::handle_kern_command(
                                                    shared,
                                                    feature_id,
                                                    &step.id,
                                                    cycle,
                                                    &repo.id,
                                                    &working_dir,
                                                    &env_files,
                                                    &command,
                                                    cmd_rx,
                                                    Some(&agent_slot),
                                                )
                                                .await?
                                                {
                                                    crate::delegated::FollowUp::Continue(mut response) => {
                                                        // The payload may carry its own id; the provider waits on this one.
                                                        response.request_id = request_id;
                                                        stream.respond(response).await?;
                                                        continue;
                                                    }
                                                    crate::delegated::FollowUp::HaltPaused => {
                                                        let _ = provider.interrupt_turn(&session).await;
                                                        return finish_paused_repo_turn(
                                                            shared,
                                                            feature_id,
                                                            &step.id,
                                                            cycle,
                                                            &execution_key,
                                                            &repo.id,
                                                            pause_interrupted,
                                                            &git_cli,
                                                            &baselines,
                                                        )
                                                        .await.map(Some);
                                                    }
                                                    crate::delegated::FollowUp::HaltCancelled => {
                                                        let _ = provider.interrupt_turn(&session).await;
                                                        let _ = provider.close(session).await;
                                                        return Ok(Some(InternalStepOutcome::Cancelled));
                                                    }
                                                }
                                            }
                                            let task_kind = match kind {
                                                AgentRequestKind::Permission => HumanTaskKind::Permission,
                                                AgentRequestKind::Question => HumanTaskKind::Question,
                                            };
                                            let options = if kind == AgentRequestKind::Permission {
                                                vec![
                                                    HumanTaskOption {
                                                        id: "approve".to_owned(),
                                                        label: "Permitir".to_owned(),
                                                        description: None,
                                                    },
                                                    HumanTaskOption {
                                                        id: "deny".to_owned(),
                                                        label: "Denegar".to_owned(),
                                                        description: None,
                                                    },
                                                ]
                                            } else {
                                                vec![]
                                            };
                                            let logical_key = format!(
                                                "{}:{}:{cycle}{run_suffix}:{}:{request_id}",
                                                if kind == AgentRequestKind::Permission {
                                                    "permission"
                                                } else {
                                                    "question"
                                                },
                                                step.id,
                                                repo.id
                                            );
                                            let resolved_now = if let Some(existing) = shared
                                                .store
                                                .find_task_by_logical_key(feature_id, &logical_key)
                                                .await?
                                            {
                                                match existing.status {
                                                    HumanTaskStatus::Resolved => Some(existing),
                                                    HumanTaskStatus::Pending => None,
                                                    HumanTaskStatus::Cancelled => None,
                                                }
                                            } else {
                                                None
                                            };
                                            let task_id = if let Some(existing) = shared
                                                .store
                                                .find_task_by_logical_key(feature_id, &logical_key)
                                                .await?
                                                && existing.status == HumanTaskStatus::Pending
                                            {
                                                existing.id
                                            } else if resolved_now.is_none() {
                                                let created = shared
                                                    .store
                                                    .create_human_task_with_key(
                                                        NewHumanTask {
                                                            feature_id: feature_id.to_owned(),
                                                            step: step.id.clone(),
                                                            kind: task_kind,
                                                            title,
                                                            instructions_md: details.unwrap_or_default(),
                                                            options,
                                                            expected_response: "Responder al pedido del agente.".to_owned(),
                                                        },
                                                        Some(&logical_key),
                                                        Some(&shared.redactor),
                                                    )
                                                    .await?;
                                                let id = created.task.id.clone();
                                                shared.events.publish(FeatureNotification::TaskCreated(
                                                    task_record_to_protocol(created.task),
                                                ));
                                                shared.events.publish(FeatureNotification::FeatureUpdated(
                                                    feature_to_summary(&created.feature),
                                                ));
                                                id
                                            } else {
                                                resolved_now
                                                    .as_ref()
                                                    .map(|task| task.id.clone())
                                                    .unwrap_or_default()
                                            };

                                            if let Some(existing) = resolved_now {
                                                let resp = existing.response.unwrap_or_default();
                                                let decision = match (kind, resp.selected_option.as_deref()) {
                                                    (AgentRequestKind::Permission, Some("deny" | "reject")) => {
                                                        AgentRequestDecision::Deny
                                                    }
                                                    (AgentRequestKind::Permission, _) => {
                                                        AgentRequestDecision::Approve
                                                    }
                                                    (AgentRequestKind::Question, _) => AgentRequestDecision::Answer,
                                                };
                                                stream
                                                    .respond(
                                                        AgentRequestResponse {
                                                            request_id,
                                                            decision,
                                                            text: resp.text,
                                                            payload: resp.data,
                                                        },
                                                    )
                                                    .await?;
                                                continue;
                                            }

                                            match crate::work_queue::wait_for_user(shared, &task_id, cmd_rx, Some(&agent_slot)).await? {
                                                TaskWaitOutcome::Resolved(resolved_task) => {
                                                    let resp = resolved_task.response.unwrap_or_default();
                                                    let decision = match (kind, resp.selected_option.as_deref()) {
                                                        (AgentRequestKind::Permission, Some("deny" | "reject")) => {
                                                            AgentRequestDecision::Deny
                                                        }
                                                        (AgentRequestKind::Permission, _) => {
                                                            AgentRequestDecision::Approve
                                                        }
                                                        (AgentRequestKind::Question, _) => {
                                                            AgentRequestDecision::Answer
                                                        }
                                                    };
                                                    stream
                                                        .respond(
                                                            AgentRequestResponse {
                                                                request_id,
                                                                decision,
                                                                text: resp.text,
                                                                payload: resp.data,
                                                            },
                                                        )
                                                        .await?;
                                                }
                                                TaskWaitOutcome::Cancelled => {
                                                    let _ = provider.interrupt_turn(&session).await;
                                                    let _ = provider.close(session).await;
                                                    return Ok(Some(InternalStepOutcome::Cancelled));
                                                }
                                                TaskWaitOutcome::Paused => {
                                                    let _ = provider.interrupt_turn(&session).await;
                                                    return finish_paused_repo_turn(
                                                        shared,
                                                        feature_id,
                                                        &step.id,
                                                        cycle,
                                                        &execution_key,
                                                        &repo.id,
                                                        pause_interrupted,
                                                        &git_cli,
                                                        &baselines,
                                                    )
                                                    .await.map(Some);
                                                }
                                            }
                                        }
                                        AgentEvent::Message {
                                            text,
                                            structured_output: so,
                                            ..
                                        } => {
                                            if !text.is_empty() {
                                                final_text = text;
                                            }
                                            if so.is_some() {
                                                structured_output = so;
                                            }
                                        }
                                        AgentEvent::TurnCompleted {
                                            final_text: ft,
                                            structured_output: so,
                                            ..
                                        } => {
                                            shared.usage_limits.note_success(&unit_model.provider);
                                            shared.usage_limits.clear_start_failures(feature_id);
                                            if !ft.is_empty() {
                                                final_text = ft;
                                            }
                                            if so.is_some() {
                                                structured_output = so;
                                            }
                                            break;
                                        }
AgentEvent::TurnFailed { message, .. }
    if !corrected
        && !repair_ids.is_empty()
        && message.contains(SCHEMA_REJECTION) =>
{
    schema_error = Some(message);
    break;
}
                                        AgentEvent::TurnFailed { error_class, message, reset_at, .. } => {
                                            let outside =
                                                verify_against_baselines(&git_cli, &baselines).await;
                                            if !outside.is_empty() {
                                                return Ok(Some(InternalStepOutcome::Blocked {
                                                    reason: format_outside_writes_reason(&outside),
                                                }));
                                            }
                                            match crate::task_attempts::judge_failure(
                                                shared,
                                                feature_id,
                                                task_ref.as_ref(),
                                                agent_def,
                                                &unit_model.provider,
                                                error_class,
                                                reset_at.as_deref(),
                                            )
                                            .await?
                                            {
                                                crate::task_attempts::FailureVerdict::Wait => {
                                                    unit_retry = Some(crate::task_attempts::UnitRetry::Limit);
                                                    return Ok(None);
                                                }
                                                crate::task_attempts::FailureVerdict::Retry => {
                                                    unit_retry = Some(crate::task_attempts::UnitRetry::Failed { message });
                                                    return Ok(None);
                                                }
                                                crate::task_attempts::FailureVerdict::Fail => {}
                                            }
                                            let findings = vec![message];
                                            let findings_json = serde_json::to_string(&findings)?;
                                            shared
                                                .store
                                                .update_repo_turn(
                                                    feature_id,
                                                    &step.id,
                                                    cycle,
                                                    &execution_key,
                                                    &repo.id,
                                                    RepoTurnUpdate::Failed { findings_json },
                                                )
                                                .await?;
                                            return Ok(Some(InternalStepOutcome::Failed { findings }));
                                        }
AgentEvent::UsageWarning { reset_at } => {
    shared.usage_limits.record_warning(
        &unit_model.provider,
        reset_at.as_deref(),
        shared.clock.now_ms(),
    );
}
AgentEvent::Usage {
    input_tokens,
    output_tokens,
    cache_read_tokens,
    cache_write_tokens,
    cost_usd,
} => {
    usage.observe(
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost_usd,
    );
}
                                        AgentEvent::ToolStarted { call_id, input, .. } => {
                                            if let Some(command) = tool_command_text(&input) {
                                                tool_commands.insert(call_id, command);
                                            }
                                        }
                                        AgentEvent::ToolFinished { call_id, output, is_error, .. } => {
                                            let rendered = output.as_str().unwrap_or("").to_owned();
                                            let rendered = if rendered.is_empty() {
                                                output.to_string()
                                            } else {
                                                rendered
                                            };
                                            // Tools can run in parallel: only the call that failed is retried.
                                            let command = tool_commands.remove(&call_id);
                                            if is_developer
                                                && is_error
                                                && crate::delegated::output_is_sandbox_block(&rendered)
                                                && let Some(command) = command
                                                && !crate::delegated::command_exposes(&command)
                                            {
                                                let command = crate::delegated::KernCommand {
                                                    request_id: run_request_id(&format!("sandbox-{call_id}")),
                                                    purpose: "sandbox".to_owned(),
                                                    command,
                                                    variables: Vec::new(),
                                                    criteria: Vec::new(),
                                                    sandbox_blocked: true,
                                                };
                                                match crate::delegated::handle_kern_command(
                                                    shared,
                                                    feature_id,
                                                    &step.id,
                                                    cycle,
                                                    &repo.id,
                                                    &working_dir,
                                                    &env_files,
                                                    &command,
                                                    cmd_rx,
                                                    Some(&agent_slot),
                                                )
                                                .await?
                                                {
                                                    crate::delegated::FollowUp::Continue(response) => {
                                                        kern_notes.push(kern_note(&command, &response));
                                                    }
                                                    crate::delegated::FollowUp::HaltPaused => {
                                                        let _ = provider.interrupt_turn(&session).await;
                                                        return finish_paused_repo_turn(
                                                            shared,
                                                            feature_id,
                                                            &step.id,
                                                            cycle,
                                                            &execution_key,
                                                            &repo.id,
                                                            pause_interrupted,
                                                            &git_cli,
                                                            &baselines,
                                                        )
                                                        .await.map(Some);
                                                    }
                                                    crate::delegated::FollowUp::HaltCancelled => {
                                                        let _ = provider.interrupt_turn(&session).await;
                                                        let _ = provider.close(session).await;
                                                        return Ok(Some(InternalStepOutcome::Cancelled));
                                                    }
                                                }
                                            }
                                        }
                                        // Claude resumes by the id its CLI gave the
                                        // conversation, which outlives a restart of kernd.
                                        AgentEvent::SessionStarted { session_id, .. }
                                            if unit_model.provider == "claude"
                                                && session_id != session.id =>
                                        {
                                            shared
                                                .store
                                                .upsert_agent_session(
                                                    feature_id,
                                                    &step.id,
                                                    &agent_def.id,
                                                    &session_key,
                                                    &unit_model.provider,
                                                    &session_id,
                                                    "open",
                                                )
                                                .await?;
                                        }
                                        _ => {}
                                    }
                                }
                                Err(err) => {
                                    stream.flush().await;
                                    let outside = verify_against_baselines(&git_cli, &baselines).await;
                                    if !outside.is_empty() {
                                        return Ok(Some(InternalStepOutcome::Blocked {
                                            reason: format_outside_writes_reason(&outside),
                                        }));
                                    }
                                    let findings = vec![err.to_string()];
                                    let findings_json = serde_json::to_string(&findings)?;
                                    shared
                                        .store
                                        .update_repo_turn(
                                            feature_id,
                                            &step.id,
                                            cycle,
                                            &execution_key,
                                            &repo.id,
                                            RepoTurnUpdate::Failed { findings_json },
                                        )
                                        .await?;
                                    return Ok(Some(InternalStepOutcome::Failed { findings }));
                                }
                            }
                        }
                    }
                }

match &mut step_usage {
    Some(total) => total.add_turn(&usage),
    None => step_usage = Some(usage),
}

                if let Some(value) =
                    crate::plan_schema::extract_json_object(&final_text, structured_output.as_ref())
                {
                    if is_developer {
                        let manuals = crate::delegated::parse_manual_checks(&value);
                        crate::delegated::record_manual_checks(
                            shared, feature_id, &step.id, cycle, &repo.id, &manuals,
                        )
                        .await?;
                        let mut commands = crate::delegated::parse_structured_commands(&value);
                        if !commands.is_empty() {
                            for command in &mut commands {
                                // A repeated id in a later turn is a new run, not a replay.
                                if follow_ups > 0 {
                                    command.request_id =
                                        format!("turn-{follow_ups}/{}", command.request_id);
                                }
command.request_id = run_request_id(&command.request_id);
                                match crate::delegated::handle_kern_command(
                                    shared,
                                    feature_id,
                                    &step.id,
                                    cycle,
                                    &repo.id,
                                    &working_dir,
                                    &env_files,
                                    command,
                                    cmd_rx,
                                Some(&agent_slot),
                                )
                                .await?
                                {
                                    crate::delegated::FollowUp::Continue(response) => {
                                        kern_notes.push(kern_note(command, &response));
                                    }
                                    crate::delegated::FollowUp::HaltPaused => {
                                        let _ = provider.interrupt_turn(&session).await;
                                        return finish_paused_repo_turn(
                                            shared, feature_id, &step.id, cycle, &execution_key, &repo.id, pause_interrupted,
                                            &git_cli, &baselines,
                                        )
                                        .await.map(Some);
                                    }
                                    crate::delegated::FollowUp::HaltCancelled => {
                                        let _ = provider.close(session.clone()).await;
                                        return Ok(Some(InternalStepOutcome::Cancelled));
                                    }
                                }
                            }
                        }
                        let question_scope =
 format!("{}:{cycle}{run_suffix}:{}:{follow_ups}", step.id, repo.id);
                        for question in crate::delegated::parse_questions(&value) {
                            if !question.waits_for_answer() {
                                crate::delegated::leave_side_question(
                                    shared, feature_id, &step.id, &question,
                                )
                                .await?;
                                continue;
                            }
                            match crate::delegated::ask_question(
                                shared, feature_id, &step.id, &question_scope, &question, cmd_rx, Some(&agent_slot),
                            )
                            .await?
                            {
                                crate::delegated::QuestionAnswer::Answered(answer) => {
                                    answered_question = true;
                                    let from = if answer.starts_with(crate::delegated::TECH_LEAD_MARK) {
                                        "Respuesta"
                                    } else {
                                        "Respuesta del usuario"
                                    };
                                    kern_notes.push(format!(
                                        "Pregunta: {}\n{from}: {answer}",
                                        question.question
                                    ));
                                }
                                crate::delegated::QuestionAnswer::Paused => {
                                    let _ = provider.interrupt_turn(&session).await;
                                    return finish_paused_repo_turn(
                                        shared, feature_id, &step.id, cycle, &execution_key, &repo.id, pause_interrupted,
                                        &git_cli, &baselines,
                                    )
                                    .await.map(Some);
                                }
                                crate::delegated::QuestionAnswer::Cancelled => {
                                    let _ = provider.close(session.clone()).await;
                                    return Ok(Some(InternalStepOutcome::Cancelled));
                                }
                            }
                        }
                    } else if !crate::delegated::parse_structured_commands(&value).is_empty() {
                        final_text.push_str(
                        "\n[Kern rechazó comandos delegados: solo un Developer con permiso de escritura puede ejecutarlos.]",
                    );
                    }
                }
                // A plan step is only done with a readable plan for this repository.
                if agent_def.deliverable == Deliverable::Plan {
                    let parsed = crate::plan_schema::extract_json_object(
                        &final_text,
                        structured_output.as_ref(),
                    )
                    .ok_or_else(|| "la respuesta no trae un plan en JSON".to_owned())
                    .and_then(|value| crate::plan_schema::validate_plan_output(&value))
                    .and_then(|plan| {
                        match crate::plan_schema::repo_plan(&plan, &repo.name, &repo.id) {
                            Some(_) => Ok(plan),
                            None => Err(format!(
                                "el plan no tiene una entrada para el repositorio '{}'",
                                repo.name
                            )),
                        }
                    })
                    .and_then(|mut plan| {
                        let names: Vec<&str> = ws
                            .repositories
                            .iter()
                            .flat_map(|item| [item.name.as_str(), item.id.as_str()])
                            .collect();
                        crate::plan_schema::resolve_local_setup(
                            &mut plan,
                            &repo.name,
                            &names,
                            &later_step_ids(workflow, step_index),
                        )?;
                        Ok(plan)
                    });
                    let parsed = match parsed {
                        Ok(mut plan) => {
                            // The Architect runs once per repository in the same step.
                            if let Some(previous) =
                                shared.store.latest_feature_plan(feature_id).await?
                                && previous.step_id == step.id
                                && previous.cycle == cycle
                                && let Some(previous) =
                                    crate::evidence::plan_from_json(&previous.plan_json)
                            {
                                plan = crate::plan_schema::merge_repo_turn(
                                    previous, plan, &repo.name, &repo.id,
                                );
                            }
                            // Only the merged plan, after the last repository, can show a
                            // criterion that no task covers.
                            if last_repo_id.as_deref() == Some(repo.id.as_str()) {
                                let criteria: Vec<String> =
                                    serde_json::from_str::<protocol::Brief>(&brief_json)
                                        .map(|brief| {
                                            brief
                                                .acceptance_criteria
                                                .into_iter()
                                                .map(|criterion| criterion.id)
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                crate::plan_tasks::check_criteria_coverage(&plan, &criteria)
                                    .map(|()| plan)
                            } else {
                                Ok(plan)
                            }
                        }
                        Err(err) => Err(err),
                    };
                    match parsed {
                        Ok(plan) => {
                            shared
                                .store
                                .save_feature_plan(&store::FeaturePlanRecord {
                                    feature_id: feature_id.to_owned(),
                                    step_id: step.id.clone(),
                                    cycle,
                                    plan_json: serde_json::to_string(&plan)?,
                                    created_at: String::new(),
                                })
                                .await?;
                        }
                        // One correction in the same session before giving up.
                        Err(err) if follow_ups == 0 => kern_notes.push(format!(
                            "El plan no es válido: {err}. Devolvé solo el JSON del plan, con una entrada para `{}`.",
                            repo.name
                        )),
                        Err(err) => {
                            let findings = vec![format!("{}|plan|{err}", repo.id)];
                            let findings_json = serde_json::to_string(&findings)?;
                            shared
                                .store
                                .update_repo_turn(
                                    feature_id,
                                    &step.id,
                                    cycle,
                                    &execution_key,
                                    &repo.id,
                                    RepoTurnUpdate::Failed { findings_json },
                                )
                                .await?;
                            return Ok(Some(InternalStepOutcome::Failed { findings }));
                        }
                    }
                }
                if final_text.is_empty() && structured_output.is_none() {
                    final_text = previous_text;
                    structured_output = previous_output;
                }
                let notes = kern_notes.join("\n\n");
                // The limit stops an agent that loops alone. An answer always reaches it.
                let follows_up = !kern_notes.is_empty()
                    && (follow_ups < MAX_KERN_FOLLOW_UPS || answered_question);
                if !corrected
                    && !repair_ids.is_empty()
                    && (schema_error.is_some() || !follows_up)
                    && let Some(problem) = schema_error.or_else(|| {
                        read_finding_responses(
                            structured_output.as_ref(),
                            &final_text,
                            &repair_ids,
                            scope.require_reproduction,
                        )
                        .err()
                    })
                {
                    let outside = verify_against_baselines(&git_cli, &baselines).await;
                    if !outside.is_empty() {
                        return Ok(Some(InternalStepOutcome::Blocked {
                            reason: format_outside_writes_reason(&outside),
                        }));
                    }
                    corrected = true;
                    next_prompt = finding_responses_correction(
                        &problem,
                        &repair_ids,
                        scope.require_reproduction,
                    );
                    if !notes.is_empty() {
                        next_prompt = format!("# Resultado de Kern\n{notes}\n\n{next_prompt}");
                    }
                    continue;
                }
                if !follows_up {
                    // A repair answer is JSON, so the notes would make it unreadable.
                    if !notes.is_empty() && repair_ids.is_empty() {
                        final_text.push('\n');
                        final_text.push_str(&notes);
                    }
                    break;
                }
                follow_ups += 1;
                next_prompt = format!(
                    "# Resultado de Kern\n{notes}\n\nSeguí con el plan teniendo en cuenta estos resultados. Si ya terminaste, cerrá con el resumen final."
                );
                if !repair_ids.is_empty() {
                    next_prompt.push_str(
                        " El resumen final es el JSON con `findingResponses` de los hallazgos asignados.",
                    );
                }
            }

            Ok(None)
        }.await;

            // The turn is over: the slot goes back before checks, QA or installs run.
            drop(agent_slot);
            // Each task has its own session and a session can be a live process. A paused
            // write turn never resumes it: it runs again in a new one.
            let session_ends = match &turn_outcome {
                Ok(Some(InternalStepOutcome::Paused)) => write,
                Ok(None) => tasked || unit_retry.is_some(),
                Ok(Some(InternalStepOutcome::Failed { .. })) | Err(_) => tasked,
                Ok(Some(_)) => false,
            };
            if let Some(session) = task_session
                && session_ends
                && let Err(err) = provider.close(session).await
            {
                tracing::warn!(feature_id = %feature_id, error = %err, "task session did not close");
            }
            if let Some(retry) = unit_retry.take() {
                if matches!(retry, crate::task_attempts::UnitRetry::Limit) {
                    // The wait can last hours. Closing the app meanwhile is not a crash.
                    shared
                        .store
                        .update_repo_turn(
                            feature_id,
                            &step.id,
                            cycle,
                            &execution_key,
                            &repo.id,
                            if write {
                                RepoTurnUpdate::Interrupted
                            } else {
                                RepoTurnUpdate::Pending
                            },
                        )
                        .await?;
                }
                units.push_front(unit);
                rerun = Some(retry);
                continue;
            }
            if let Some(outcome) = turn_outcome? {
                if let (Some(task), InternalStepOutcome::Failed { findings }) = (task, &outcome) {
                    crate::task_flow::set_task_status(
                        shared,
                        feature_id,
                        &repo.id,
                        &task.id,
                        store::FeatureTaskUpdate::Failed {
                            summary: findings.join("\n"),
                        },
                    )
                    .await?;
                }
                return Ok(outcome);
            }
            if shared.should_crash(&CrashPoint::MidAgentTurnBeforeCheckoutGuard {
                step_id: step.id.clone(),
                cycle,
            }) {
                return Ok(InternalStepOutcome::Crashed);
            }

            // Verify original user checkouts were NEVER modified outside the worktree (AC-2).
            let outside_changes = verify_against_baselines(&git_cli, &baselines).await;
            if !outside_changes.is_empty() {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format_outside_writes_reason(&outside_changes),
                });
            }

            // After write-agent turns, re-run install if any manifest changed.
            if agent_def.permissions == AgentPermission::Write
                && let Some(wt_rec) = wt_opt.clone()
            {
                let mut wt_info = WorktreeInfo {
                    repo_path: PathBuf::from(&repo.path),
                    path: PathBuf::from(&wt_rec.path),
                    branch: wt_rec.branch.clone(),
                    base_branch: wt_rec.base_branch.clone(),
                    base_sha: wt_rec.base_sha.clone(),
                    manifest_fingerprint: wt_rec.manifest_fingerprint.clone(),
                    installed: true,
                };
                if let Some(fingerprint) = wt_manager.changed_manifest_fingerprint(&wt_info).await?
                {
                    if let Some(command) = repo
                        .commands
                        .install
                        .as_deref()
                        .filter(|command| !command.trim().is_empty())
                    {
                        let Some(install) = crate::work_queue::run_heavy_after_turn(
                            shared,
                            feature_id,
                            cmd_rx,
                            crate::setup_flow::supervised_install(
                                &wt_info.path,
                                command,
                                &shared.redactor,
                            ),
                        )
                        .await?
                        else {
                            return Ok(InternalStepOutcome::Cancelled);
                        };
                        if let Err(log) = install {
                            return Ok(InternalStepOutcome::Blocked {
                                reason: shared.redactor.redact(&log),
                            });
                        }
                        wt_info.installed = true;
                    }
                    wt_info.manifest_fingerprint = fingerprint;
                    shared
                        .store
                        .upsert_feature_worktree(UpsertFeatureWorktree {
                            feature_id: feature_id.to_owned(),
                            repo_id: repo.id.clone(),
                            path: wt_rec.path,
                            branch: wt_rec.branch,
                            base_branch: wt_rec.base_branch,
                            base_sha: wt_rec.base_sha,
                            manifest_fingerprint: wt_info.manifest_fingerprint,
                            state: WorktreeState::Active,
                        })
                        .await?;
                }
            }

            // The task is done once its changes passed the checkout guard and any reinstall.
            if let (Some(task), Some(index)) = (task, unit) {
                let text = shared.redactor.redact(&final_text);
                let summary = if fix_work.contains_key(&task.id) {
                    // The answer is kept whole: the step reads it back, even after a restart.
                    match read_finding_responses(
                        structured_output.as_ref(),
                        &final_text,
                        &repair_ids,
                        false,
                    ) {
                        Ok(responses) => shared
                            .redactor
                            .redact_json(&crate::task_flow::response_value(&responses))
                            .to_string(),
                        Err(message) => {
                            let findings = vec![message];
                            crate::task_flow::set_task_status(
                                shared,
                                feature_id,
                                &repo.id,
                                &task.id,
                                store::FeatureTaskUpdate::Failed {
                                    summary: findings.join("\n"),
                                },
                            )
                            .await?;
                            shared
                                .store
                                .update_repo_turn(
                                    feature_id,
                                    &step.id,
                                    cycle,
                                    &execution_key,
                                    &repo.id,
                                    RepoTurnUpdate::Failed {
                                        findings_json: serde_json::to_string(&findings)?,
                                    },
                                )
                                .await?;
                            return Ok(InternalStepOutcome::Failed { findings });
                        }
                    }
                } else if text.trim().is_empty() {
                    "(sin resumen)".to_owned()
                } else {
                    crate::plan_tasks::truncate_summary(&text)
                };
                // Before it is done, so that a finished task always has its usage.
                record_task_usage(
                    shared,
                    feature_id,
                    &TaskPerformance {
                        step_id: &step.id,
                        cycle,
                        execution_key: &execution_key,
                        agent_id: &agent_def.id,
                        repo_id: &repo.id,
                        task_id: &task.id,
                    },
                    &used_model,
                    step_usage.take().unwrap_or_default(),
                    task_started.take(),
                    crate::review_flow::change_kind_from_steps(&previous_steps),
                )
                .await?;
                task_rows[index] = crate::task_flow::set_task_status(
                    shared,
                    feature_id,
                    &repo.id,
                    &task.id,
                    store::FeatureTaskUpdate::Done {
                        summary: summary.clone(),
                    },
                )
                .await?;
                task_summaries.push(format!("{}: {summary}", task.title));
                if shared.should_crash(&CrashPoint::AfterTaskDone {
                    step_id: step.id.clone(),
                    cycle,
                    repo_id: repo.id.clone(),
                    task_id: task.id.clone(),
                }) {
                    return Ok(InternalStepOutcome::Crashed);
                }
            }
        }

        if !fix_work.is_empty() {
            let answers: Vec<Value> = task_rows
                .iter()
                .filter_map(|row| serde_json::from_str::<Value>(row.summary.as_deref()?).ok())
                .filter_map(|value| value.get("findingResponses")?.as_array().cloned())
                .flatten()
                .collect();
            let value = json!({ "findingResponses": answers });
            final_text = value.to_string();
            structured_output = Some(value);
        } else if tasked {
            final_text = task_summaries.join("\n\n");
        }
        let repo_output = json!({
            "repoId": repo.id,
            "repoName": repo.name,
            "finalText": shared.redactor.redact(&final_text),
            "structuredOutput": structured_output.map(|v| shared.redactor.redact_json(&v)),
        });
        let output_json = serde_json::to_string(&repo_output)?;
        shared
            .store
            .update_repo_turn(
                feature_id,
                &step.id,
                cycle,
                &execution_key,
                &repo.id,
                RepoTurnUpdate::Done { output_json },
            )
            .await?;
        let usage = step_usage.unwrap_or_default();
        let elapsed_ms = i64::try_from(turn_started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let kind = if workflow.is_review_step(step) {
            "review"
        } else {
            "agent"
        };
        let perf_key = format!(
            "{kind}:{}:{}:{}:{cycle}:{execution_key}",
            agent_def.id, repo.id, step.id
        );
        // A turn made of tasks already recorded each one.
        let aggregate = store::review_state::NewPerformance {
            feature_id: feature_id.to_owned(),
            execution_key: perf_key,
            run_key: execution_key.clone(),
            step_id: step.id.clone(),
            provider: used_model.provider.clone(),
            model: used_model.model.clone(),
            role: agent_def.id.clone(),
            repo_id: Some(repo.id.clone()),
            task_id: None,
            change_kind: crate::review_flow::change_kind_from_steps(&previous_steps),
            cycles: cycle,
            execution_ms: Some(elapsed_ms),
            input_tokens: usage.input_tokens.and_then(|n| i64::try_from(n).ok()),
            output_tokens: usage.output_tokens.and_then(|n| i64::try_from(n).ok()),
            cache_read_tokens: usage.cache_read_tokens.and_then(|n| i64::try_from(n).ok()),
            cache_write_tokens: usage.cache_write_tokens.and_then(|n| i64::try_from(n).ok()),
            cost_usd: usage.cost_usd,
        };
        if !tasked {
            shared.store.upsert_performance(&aggregate).await?;
        }
        if shared.should_crash(&CrashPoint::AfterRepoTurnPersisted {
            step_id: step.id.clone(),
            cycle,
            repo_id: repo.id.clone(),
        }) {
            return Ok(InternalStepOutcome::Crashed);
        }
        repo_outputs.push(repo_output);
    }

    let step_output = json!({ "repos": repo_outputs });
    let output_json_str = serde_json::to_string(&step_output)?;

    // Save completed turn output BEFORE final checkpoint so crash-before-checkpoint recovery
    // does not re-send the completed turn to the provider (AC-10).
    shared
        .store
        .upsert_feature_step(UpsertFeatureStep {
            feature_id: feature_id.to_owned(),
            step_index,
            step_id: step.id.clone(),
            cycle,
            execution_key: execution_key.clone(),
            status: StepStatus::Running,
            output_json: Some(output_json_str),
            findings_json: None,
        })
        .await?;

    if shared.should_crash(&CrashPoint::AfterAgentTurnBeforeCheckpoint {
        step_id: step.id.clone(),
        cycle,
    }) {
        return Ok(InternalStepOutcome::Crashed);
    }

    crate::review_flow::finish_agent_output(
        shared,
        feature_id,
        &step.id,
        cycle,
        &execution_key,
        !is_repair_target,
        scope.require_reproduction,
        step_output,
    )
    .await
}

struct TaskPerformance<'a> {
    step_id: &'a str,
    cycle: u32,
    execution_key: &'a str,
    agent_id: &'a str,
    repo_id: &'a str,
    task_id: &'a str,
}

async fn record_task_usage(
    shared: &EngineShared,
    feature_id: &str,
    task: &TaskPerformance<'_>,
    model: &crate::task_models::ModelRef,
    usage: UsageAccumulator,
    started: Option<std::time::Instant>,
    change_kind: Option<String>,
) -> Result<(), EngineError> {
    let signed = |value: Option<u64>| value.and_then(|n| i64::try_from(n).ok());
    shared
        .store
        .upsert_performance(&store::review_state::NewPerformance {
            feature_id: feature_id.to_owned(),
            execution_key: format!(
                "agent:{}:{}:{}:{}:{}:task:{}",
                task.agent_id,
                task.repo_id,
                task.step_id,
                task.cycle,
                task.execution_key,
                task.task_id
            ),
            run_key: task.execution_key.to_owned(),
            step_id: task.step_id.to_owned(),
            provider: model.provider.clone(),
            model: model.model.clone(),
            role: task.agent_id.to_owned(),
            repo_id: Some(task.repo_id.to_owned()),
            task_id: Some(task.task_id.to_owned()),
            change_kind,
            cycles: task.cycle,
            execution_ms: started.and_then(|at| i64::try_from(at.elapsed().as_millis()).ok()),
            input_tokens: signed(usage.input_tokens),
            output_tokens: signed(usage.output_tokens),
            cache_read_tokens: signed(usage.cache_read_tokens),
            cache_write_tokens: signed(usage.cache_write_tokens),
            cost_usd: usage.cost_usd,
        })
        .await?;
    Ok(())
}

fn approval_key(step_id: &str, cycle: u32, execution_key: &str) -> String {
    if execution_key.is_empty() {
        format!("approval:{step_id}:{cycle}")
    } else {
        format!("approval:{step_id}:{cycle}:{execution_key}")
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_approval_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    approval: ApprovalKind,
    custom_title: Option<&str>,
    custom_instructions: Option<&str>,
    cycle: u32,
    execution_key: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    // Reuse the approval for this step, cycle and run, including one that was already
    // resolved before the step checkpoint was written.
    let logical_key = approval_key(&step.id, cycle, execution_key);
    let existing_by_key = shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?;
    let waited = if let Some(existing) = existing_by_key {
        match existing.status {
            HumanTaskStatus::Resolved => ApprovalWait::Ready(Box::new(existing)),
            HumanTaskStatus::Pending => {
                wait_after_approval_created(shared, step, &existing.id, false, cmd_rx).await?
            }
            HumanTaskStatus::Cancelled => ApprovalWait::Stop,
        }
    } else if let Some(existing) = shared.store.find_pending_task(feature_id, &step.id).await? {
        wait_after_approval_created(shared, step, &existing.id, false, cmd_rx).await?
    } else {
        let new_task = build_approval_task(
            shared,
            feature_id,
            step,
            approval,
            custom_title,
            custom_instructions,
            execution_key,
            workflow,
        )
        .await?;
        let created = shared
            .store
            .create_human_task_with_key(new_task, Some(&logical_key), Some(&shared.redactor))
            .await?;
        let id = created.task.id.clone();
        shared
            .events
            .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
                created.task,
            )));
        shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &created.feature,
            )));
        wait_after_approval_created(shared, step, &id, true, cmd_rx).await?
    };
    let resolved_task = match waited {
        ApprovalWait::Ready(task) => *task,
        ApprovalWait::Paused => return Ok(InternalStepOutcome::Paused),
        ApprovalWait::Stop => return Ok(InternalStepOutcome::Cancelled),
    };

    let task_id = resolved_task.id.clone();
    let resp = resolved_task.response.unwrap_or_default();
    if matches!(resp.selected_option.as_deref(), Some("reject" | "deny")) {
        let note = resp
            .text
            .unwrap_or_else(|| "Aprobación rechazada por el usuario.".to_owned());
        return Ok(InternalStepOutcome::Failed {
            findings: vec![note],
        });
    }

    // Persist user-approved (and possibly edited!) delivery texts (AC-14).
    if approval == ApprovalKind::Delivery {
        save_approved_delivery_texts(shared, feature_id, cycle, resp.data.as_ref()).await?;
    }

    let mut output = json!({
        "taskId": task_id,
        "selectedOption": resp.selected_option,
        "text": resp.text,
        "data": resp.data,
    });
    if approval == ApprovalKind::Plan
        && let Some(approval_run) = shared
            .store
            .get_feature_step_scoped(feature_id, &step.id, cycle, execution_key)
            .await?
    {
        let steps = shared.store.list_feature_steps(feature_id).await?;
        let record = shared
            .store
            .get_feature_workflow(feature_id)
            .await?
            .ok_or_else(|| EngineError::InvalidState("la feature no tiene workflow".to_owned()))?;
        let workflow =
            crate::workflow_model::stored_workflow(&record.model_json).ok_or_else(|| {
                EngineError::InvalidState(crate::workflow_model::LEGACY_WORKFLOW_REASON.to_owned())
            })?;
        output["planStepRuns"] =
            json!(crate::review_evidence::plan_runs_before_approval(
            &workflow, &steps, &approval_run,
        ).iter().map(|run| &run.id).collect::<Vec<_>>());
    }
    Ok(InternalStepOutcome::Passed {
        output: Some(output),
    })
}

enum ApprovalWait {
    Ready(Box<store::HumanTaskRecord>),
    Paused,
    Stop,
}

async fn wait_after_approval_created(
    shared: &EngineShared,
    step: &Step,
    task_id: &str,
    just_created: bool,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<ApprovalWait, EngineError> {
    if just_created
        && shared.should_crash(&CrashPoint::AfterApprovalTaskCreated {
            step_id: step.id.clone(),
        })
    {
        return Ok(ApprovalWait::Stop);
    }
    Ok(
        match wait_for_task_resolution(shared, task_id, cmd_rx).await? {
            TaskWaitOutcome::Resolved(task) => ApprovalWait::Ready(task),
            TaskWaitOutcome::Paused => ApprovalWait::Paused,
            TaskWaitOutcome::Cancelled => ApprovalWait::Stop,
        },
    )
}

#[allow(clippy::too_many_arguments)]
async fn build_approval_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    approval: ApprovalKind,
    custom_title: Option<&str>,
    custom_instructions: Option<&str>,
    execution_key: &str,
    workflow: &Workflow,
) -> Result<NewHumanTask, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let options = vec![
        HumanTaskOption {
            id: "approve".to_owned(),
            label: "Aprobar".to_owned(),
            description: None,
        },
        HumanTaskOption {
            id: "reject".to_owned(),
            label: "Rechazar".to_owned(),
            description: None,
        },
    ];

    match approval {
        ApprovalKind::Delivery => {
            let ws = shared.store.feature_workspace(&feature.id).await?;
            let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
            let wt_manager = WorktreeManager::new(shared.git_config.clone());
            let revision = match delivery_revision_of(execution_key) {
                Some(number) => shared
                    .store
                    .current_delivery_revision(feature_id)
                    .await?
                    .filter(|current| current.revision == number),
                None => None,
            };
            let revision_reason = revision
                .as_ref()
                .and_then(|current| current.reason.as_deref());

            let mut proposed_repos = Vec::new();
            for wt_rec in &worktrees {
                if wt_rec.state != WorktreeState::Active {
                    continue;
                }
                let Some(repo) = ws.repositories.iter().find(|r| r.id == wt_rec.repo_id) else {
                    continue;
                };
                let wt_info = WorktreeInfo {
                    repo_path: PathBuf::from(&repo.path),
                    path: PathBuf::from(&wt_rec.path),
                    branch: wt_rec.branch.clone(),
                    base_branch: wt_rec.base_branch.clone(),
                    base_sha: wt_rec.base_sha.clone(),
                    manifest_fingerprint: wt_rec.manifest_fingerprint.clone(),
                    installed: true,
                };
                let change_set = wt_manager.changes(&wt_info).await.unwrap_or_default();
                let scope = feature.readable_id.to_lowercase();
                let commit_message = match revision_reason.and_then(|reason| reason.lines().next())
                {
                    Some(reason) => {
                        let subject: String = reason.chars().take(72).collect();
                        format!("fix({scope}): {subject}")
                    }
                    None => format!("feat({scope}): {}", feature.title),
                };
                // A revision keeps the PR texts the user already approved.
                let approved = if revision.is_some() {
                    shared
                        .store
                        .get_feature_delivery(feature_id, &repo.id, "delivery_plan")
                        .await?
                } else {
                    None
                };
                let (approved_title, approved_body) = approved
                    .map(|plan| (plan.pr_title, plan.pr_body))
                    .unwrap_or_default();
                // The review and pull-request step rules write the text; without
                // them (or if drafting fails) Kern's plain default stays.
                let drafted = if approved_title.is_none() && approved_body.is_none() {
                    let files: Vec<String> = change_set
                        .files
                        .iter()
                        .map(|file| file.path.clone())
                        .collect();
                    crate::pr_text::draft(
                        shared,
                        crate::pr_text::PrTextInput {
                            feature_id,
                            workspace_id: &feature.workspace_id,
                            repos: &ws.repositories,
                            title: &feature.title,
                            description: &feature.description,
                            repo_name: &repo.name,
                            files: &files,
                            working_dir: &wt_info.path,
                            rules: &crate::pr_text::pr_rules(workflow),
                        },
                    )
                    .await
                } else {
                    None
                };
                let (drafted_title, drafted_body) = drafted.unzip();
                let pr_title = approved_title
                    .or(drafted_title)
                    .unwrap_or_else(|| format!("[{}] {}", feature.readable_id, feature.title));
                let pr_body = approved_body.or(drafted_body).unwrap_or_else(|| {
                    format!(
                        "## {}\n\n{}\n\nCambios en `{}`: {} archivo(s).",
                        feature.title,
                        feature.description,
                        repo.name,
                        change_set.files.len()
                    )
                });

                // Seed defaults into `feature_deliveries` so approval without edits uses them directly.
                shared
                    .store
                    .upsert_feature_delivery(UpsertFeatureDelivery {
                        feature_id: feature_id.to_owned(),
                        repo_id: repo.id.clone(),
                        step_key: "delivery_plan".to_owned(),
                        commit_message: Some(commit_message.clone()),
                        pr_title: Some(pr_title.clone()),
                        pr_body: Some(pr_body.clone()),
                        commit_sha: None,
                        pushed_sha: None,
                        pr_number: None,
                        pr_url: None,
                        stage: "proposed".to_owned(),
                    })
                    .await?;

                proposed_repos.push(json!({
                    "repoId": repo.id,
                    "repoName": repo.name,
                    "commitMessage": commit_message,
                    "prTitle": pr_title,
                    "prBody": pr_body,
                    "changes": change_set.files,
                }));
            }

            let data_json = serde_json::to_string_pretty(&delivery_proposal_json(&proposed_repos))?;
            let intro = match &revision {
                Some(current) => format!(
                    "Revisión de entrega {}: {}\n\nRevisá los cambios nuevos y el mensaje de commit antes de commitear. Un PR que ya está abierto conserva su título y su descripción.",
                    current.revision,
                    revision_reason.unwrap_or("cambio pedido")
                ),
                None => {
                    "Revisá y editá el mensaje de commit y el PR propuestos antes de commitear."
                        .to_owned()
                }
            };
            Ok(NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step.id.clone(),
                kind: HumanTaskKind::DeliveryApproval,
                title: format!("Aprobar entrega de {}", feature.readable_id),
                instructions_md: format!("{intro}\n\n```json\n{data_json}\n```"),
                options,
                expected_response: "Aprobar o rechazar entrega; podés editar commitMessage, prTitle y prBody en data.repos.".to_owned(),
            })
        }
        ApprovalKind::Plan => {
            let plan_body = shared
                .store
                .latest_feature_plan(feature_id)
                .await?
                .map(|record| record.plan_json)
                .unwrap_or_else(|| "Sin plan estructurado.".to_owned());
            let intro = custom_instructions
                .unwrap_or("Revisá el plan técnico generado antes de iniciar el desarrollo.");
            Ok(NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step.id.clone(),
                kind: HumanTaskKind::Approval,
                title: custom_title.unwrap_or("Aprobar plan técnico").to_owned(),
                instructions_md: format!("{intro}\n\n```json\n{plan_body}\n```"),
                options,
                expected_response: "Seleccioná approve o reject.".to_owned(),
            })
        }
        // A brief approval only remains in workflows written while the Setter
        // existed; a task drops it when it starts, so it asks like any other.
        ApprovalKind::Brief | ApprovalKind::Custom => Ok(NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.id.clone(),
            kind: HumanTaskKind::Approval,
            title: custom_title.unwrap_or("Aprobación requerida").to_owned(),
            instructions_md: custom_instructions.unwrap_or("").to_owned(),
            options,
            expected_response: "Seleccioná approve o reject.".to_owned(),
        }),
    }
}

async fn save_approved_delivery_texts(
    shared: &EngineShared,
    feature_id: &str,
    _cycle: u32,
    data: Option<&Value>,
) -> Result<(), EngineError> {
    let Some(repos_arr) = data.and_then(|d| d.get("repos")).and_then(Value::as_array) else {
        return Ok(());
    };
    for item in repos_arr {
        let Some(repo_id) = item.get("repoId").and_then(Value::as_str) else {
            continue;
        };
        let commit_message = item
            .get("commitMessage")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let pr_title = item
            .get("prTitle")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let pr_body = item
            .get("prBody")
            .and_then(Value::as_str)
            .map(str::to_owned);

        shared
            .store
            .upsert_feature_delivery(UpsertFeatureDelivery {
                feature_id: feature_id.to_owned(),
                repo_id: repo_id.to_owned(),
                step_key: "delivery_plan".to_owned(),
                commit_message,
                pr_title,
                pr_body,
                commit_sha: None,
                pushed_sha: None,
                pr_number: None,
                pr_url: None,
                stage: "approved".to_owned(),
            })
            .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_kern_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    kern: KernStepKind,
    cycle: u32,
    execution_key: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    match kern {
        KernStepKind::Commit => {
            // The work of a stage is pushed once, with the whole stage; a task with
            // its own pull request is pushed here, or the pull request has no branch.
            let cover = crate::backlog_run::cover_of(shared, feature_id).await?;
            let committed = execute_commit_step(
                shared,
                feature_id,
                step,
                cycle,
                execution_key,
                crate::backlog_run::commit_pushes_task_branch(
                    cover.as_ref().map(|cover| cover.delivery),
                ),
            )
            .await?;
            match cover {
                Some(cover)
                    if matches!(committed, InternalStepOutcome::Passed { .. })
                        && crate::backlog_run::integration_step(workflow)
                            == KernStepKind::Commit =>
                {
                    crate::backlog_run::integrate(shared, feature_id, &cover, &step.id, cmd_rx)
                        .await
                }
                _ => Ok(committed),
            }
        }
        KernStepKind::PullRequest => {
            execute_pr_step(shared, feature_id, step, cycle, execution_key).await
        }
    }
}

async fn execute_commit_step(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    cycle: u32,
    execution_key: &str,
    push: bool,
) -> Result<InternalStepOutcome, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    let delivery = Delivery::new(GitCli::new(shared.git_config.clone()));
    let step_key = if execution_key.is_empty() {
        format!("{}/{cycle}", step.id)
    } else {
        format!("{}/{cycle}/{execution_key}", step.id)
    };

    let mut summary_items = Vec::new();

    for wt_rec in &worktrees {
        if wt_rec.state != WorktreeState::Active {
            continue;
        }
        let Some(repo) = ws.repositories.iter().find(|r| r.id == wt_rec.repo_id) else {
            continue;
        };
        let wt_info = WorktreeInfo {
            repo_path: PathBuf::from(&repo.path),
            path: PathBuf::from(&wt_rec.path),
            branch: wt_rec.branch.clone(),
            base_branch: wt_rec.base_branch.clone(),
            base_sha: wt_rec.base_sha.clone(),
            manifest_fingerprint: wt_rec.manifest_fingerprint.clone(),
            installed: true,
        };

        if let Some(existing) = shared
            .store
            .get_feature_delivery(feature_id, &repo.id, &step_key)
            .await?
            && (existing.pushed_sha.is_some() || existing.stage == "nothing_to_commit")
        {
            let item = json!({
                "repoId": repo.id,
                "repoName": repo.name,
                "commitSha": existing.commit_sha,
                "pushedSha": existing.pushed_sha,
                "reused": true,
            });
            summary_items.push(item);
            continue;
        }

        let planned = shared
            .store
            .get_feature_delivery(feature_id, &repo.id, "delivery_plan")
            .await?;
        let commit_message = planned
            .as_ref()
            .and_then(|d| d.commit_message.clone())
            .unwrap_or_else(|| {
                format!(
                    "feat({}): {}",
                    feature.readable_id.to_lowercase(),
                    feature.title
                )
            });
        let pr_title = planned.as_ref().and_then(|d| d.pr_title.clone());
        let pr_body = planned.as_ref().and_then(|d| d.pr_body.clone());

        if let Err(err) = delivery.stage_and_scan(&wt_info, &[]).await {
            return match err {
                DeliveryError::SecretsStaged { .. } => Ok(InternalStepOutcome::Blocked {
                    reason: err.to_string(),
                }),
                other => Err(EngineError::Delivery(other)),
            };
        }

        let commit_sha = match delivery
            .commit_once(&wt_info, feature_id, &step_key, &commit_message)
            .await
        {
            Ok(CommitOutcome::Created(sha) | CommitOutcome::Existing(sha)) => Some(sha),
            Ok(CommitOutcome::NothingToCommit) => None,
            Err(err) => {
                return Ok(InternalStepOutcome::Blocked {
                    reason: err.to_string(),
                });
            }
        };

        let mut pushed_sha = None;
        if push && let Some(ref sha) = commit_sha {
            match delivery.push_ff_only(&wt_info, &wt_info.branch).await {
                Ok(_) => pushed_sha = Some(sha.clone()),
                Err(err) => {
                    return Ok(InternalStepOutcome::Blocked {
                        reason: err.to_string(),
                    });
                }
            }
        }

        shared
            .store
            .upsert_feature_delivery(UpsertFeatureDelivery {
                feature_id: feature_id.to_owned(),
                repo_id: repo.id.clone(),
                step_key: step_key.clone(),
                commit_message: Some(commit_message),
                pr_title,
                pr_body,
                commit_sha: commit_sha.clone(),
                pushed_sha: pushed_sha.clone(),
                pr_number: None,
                pr_url: None,
                stage: if pushed_sha.is_some() {
                    "pushed".to_owned()
                } else {
                    "nothing_to_commit".to_owned()
                },
            })
            .await?;

        let item = json!({
            "repoId": repo.id,
            "repoName": repo.name,
            "commitSha": commit_sha,
            "pushedSha": pushed_sha,
        });
        emit_feature_event(shared, feature_id, FeatureEventKind::Delivery, item.clone()).await?;
        summary_items.push(item);
    }

    if shared.should_crash(&CrashPoint::AfterCommitAndPushBeforePr {
        step_id: step.id.clone(),
    }) {
        return Ok(InternalStepOutcome::Crashed);
    }

    Ok(InternalStepOutcome::Passed {
        output: Some(json!({ "deliveries": summary_items })),
    })
}

#[allow(clippy::too_many_arguments)]
async fn execute_pr_step(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    cycle: u32,
    execution_key: &str,
) -> Result<InternalStepOutcome, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    let delivery = Delivery::new(GitCli::new(shared.git_config.clone()));
    let step_key = if execution_key.is_empty() {
        format!("{}/{cycle}", step.id)
    } else {
        format!("{}/{cycle}/{execution_key}", step.id)
    };

    let mut prs: Vec<PrRef> = Vec::new();
    let mut pr_records: Vec<(String, PrRef)> = Vec::new();
    let mut unchanged_repos: Vec<&str> = Vec::new();

    for wt_rec in &worktrees {
        if wt_rec.state != WorktreeState::Active {
            continue;
        }
        let Some(repo) = ws.repositories.iter().find(|r| r.id == wt_rec.repo_id) else {
            continue;
        };
        if let Some(existing) = shared
            .store
            .get_feature_delivery(feature_id, &repo.id, &step_key)
            .await?
            && let (Some(number), Some(url)) = (existing.pr_number, existing.pr_url.clone())
        {
            let pr = PrRef {
                repo_name: repo.name.clone(),
                repo_path: PathBuf::from(&wt_rec.path),
                number,
                url: url.clone(),
                reused: true,
            };
            emit_feature_event(
                shared,
                feature_id,
                FeatureEventKind::Delivery,
                json!({
                    "repoId": repo.id,
                    "repoName": repo.name,
                    "prNumber": number,
                    "prUrl": url,
                    "reused": true,
                }),
            )
            .await?;
            prs.push(pr.clone());
            pr_records.push((repo.id.clone(), pr));
            continue;
        }

        let planned = shared
            .store
            .get_feature_delivery(feature_id, &repo.id, "delivery_plan")
            .await?;
        let pr_title = planned
            .as_ref()
            .and_then(|d| d.pr_title.clone())
            .unwrap_or_else(|| format!("[{}] {}", feature.readable_id, feature.title));
        let pr_body = planned
            .as_ref()
            .and_then(|d| d.pr_body.clone())
            .unwrap_or_else(|| format!("## {}\n\n{}", feature.title, feature.description));
        let pr_body = crate::delegated::with_side_questions(
            &pr_body,
            &shared.store.list_pending_side_tasks(feature_id).await?,
        );

        let wt_path = PathBuf::from(&wt_rec.path);
        match delivery
            .needs_pr(&wt_path, &wt_rec.branch, &wt_rec.base_sha)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                unchanged_repos.push(&repo.name);
                continue;
            }
            Err(err) => {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format!(
                        "No se pudo comprobar si '{}' necesita un PR: {err}",
                        repo.name
                    ),
                });
            }
        }
        // The commit step does not push a task of a stage, and a task retried after
        // a block may never have been pushed: the pull request needs its branch.
        let wt_info = WorktreeInfo {
            repo_path: PathBuf::from(&repo.path),
            path: wt_path.clone(),
            branch: wt_rec.branch.clone(),
            base_branch: wt_rec.base_branch.clone(),
            base_sha: wt_rec.base_sha.clone(),
            manifest_fingerprint: wt_rec.manifest_fingerprint.clone(),
            installed: true,
        };
        if let Err(err) = delivery.push_ff_only(&wt_info, &wt_info.branch).await {
            return Ok(InternalStepOutcome::Blocked {
                reason: format!("No se pudo subir la rama de '{}': {err}", repo.name),
            });
        }
        let pr = match delivery
            .ensure_pr(
                &repo.name,
                &wt_path,
                &wt_rec.branch,
                &wt_rec.base_branch,
                &pr_title,
                &pr_body,
            )
            .await
        {
            Ok(pr) => pr,
            Err(err) => {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format!("No se pudo crear/obtener el PR para '{}': {err}", repo.name),
                });
            }
        };

        shared
            .store
            .upsert_feature_delivery(UpsertFeatureDelivery {
                feature_id: feature_id.to_owned(),
                repo_id: repo.id.clone(),
                step_key: step_key.clone(),
                commit_message: None,
                pr_title: Some(pr_title),
                pr_body: Some(pr_body),
                commit_sha: None,
                pushed_sha: None,
                pr_number: Some(pr.number),
                pr_url: Some(pr.url.clone()),
                stage: crate::pr_watch::OPEN.to_owned(),
            })
            .await?;
        // Another dev reviewed the task: their review goes on its pull request.
        if !pr.reused
            && crate::backlog_run::cover_of(shared, feature_id)
                .await?
                .is_some_and(|cover| cover.per_task())
        {
            crate::pr_watch::post_review(shared, feature_id, &repo.id, &wt_path, pr.number).await;
        }

        emit_feature_event(
            shared,
            feature_id,
            FeatureEventKind::Delivery,
            json!({
                "repoId": repo.id,
                "repoName": repo.name,
                "prNumber": pr.number,
                "prUrl": pr.url,
                "reused": pr.reused,
            }),
        )
        .await?;

        prs.push(pr.clone());
        pr_records.push((repo.id.clone(), pr));
    }

    if prs.is_empty() && !unchanged_repos.is_empty() {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!(
                "No hay cambios para entregar en: {}.",
                unchanged_repos.join(", ")
            ),
        });
    }

    if prs.len() > 1
        && let Err(err) = delivery.link_related_prs(&prs).await
    {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!("No se pudieron linkear los PRs relacionados: {err}"),
        });
    }

    crate::review_flow::record_delivery_revision(shared, feature_id, execution_key, &pr_records)
        .await
}

pub(crate) async fn persisted_halt(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<InternalStepOutcome>, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    Ok(match feature.status.as_str() {
        "paused" => Some(InternalStepOutcome::Paused),
        "cancelled" | "blocked" | "completed" | "failed" => Some(InternalStepOutcome::Cancelled),
        _ => None,
    })
}

#[allow(clippy::too_many_arguments)]
async fn finish_paused_repo_turn(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    execution_key: &str,
    repo_id: &str,
    write: bool,
    git_cli: &GitCli,
    baselines: &[crate::checkout_guard::RepoCheckoutBaseline],
) -> Result<InternalStepOutcome, EngineError> {
    let outside = verify_against_baselines(git_cli, baselines).await;
    if !outside.is_empty() {
        return Ok(InternalStepOutcome::Blocked {
            reason: format_outside_writes_reason(&outside),
        });
    }
    // The baseline check only sees writes outside the allowed area: an interrupted
    // write turn may already have edited its worktree, so it runs again knowing that.
    // Read turns have no effects and can be retried on resume.
    let update = if write {
        RepoTurnUpdate::Interrupted
    } else {
        RepoTurnUpdate::Pending
    };
    shared
        .store
        .update_repo_turn(feature_id, step_id, cycle, execution_key, repo_id, update)
        .await?;
    Ok(InternalStepOutcome::Paused)
}

pub(crate) enum TaskWaitOutcome {
    Resolved(Box<store::HumanTaskRecord>),
    Paused,
    Cancelled,
}

pub(crate) async fn wait_for_task_resolution(
    shared: &EngineShared,
    task_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<TaskWaitOutcome, EngineError> {
    loop {
        let task = shared.store.get_human_task(task_id).await?;
        match task.status {
            HumanTaskStatus::Resolved => return Ok(TaskWaitOutcome::Resolved(Box::new(task))),
            HumanTaskStatus::Cancelled => return Ok(TaskWaitOutcome::Cancelled),
            HumanTaskStatus::Pending => {}
        }

        let Some(cmd) = cmd_rx.recv().await else {
            return Ok(TaskWaitOutcome::Cancelled);
        };
        match cmd {
            RunnerCommand::Cancel => return Ok(TaskWaitOutcome::Cancelled),
            RunnerCommand::Pause => return Ok(TaskWaitOutcome::Paused),
            RunnerCommand::TaskResolved { .. } | RunnerCommand::Resume => {}
        }
    }
}

fn select_agent_repos(
    agent: &AgentDef,
    workspace_repos: &[Repository],
    worktrees: &[store::FeatureWorktreeRecord],
) -> Vec<(Repository, Option<store::FeatureWorktreeRecord>)> {
    let mut out = Vec::new();
    for wt in worktrees {
        if wt.state != WorktreeState::Active {
            continue;
        }
        let Some(repo) = workspace_repos.iter().find(|r| r.id == wt.repo_id) else {
            continue;
        };
        if let Some(allowed) = &agent.repos
            && !allowed.iter().any(|name| name == &repo.name)
        {
            continue;
        }
        out.push((repo.clone(), Some(wt.clone())));
    }

    if out.is_empty() {
        for repo in workspace_repos {
            if let Some(allowed) = &agent.repos
                && !allowed.iter().any(|name| name == &repo.name)
            {
                continue;
            }
            out.push((repo.clone(), None));
        }
    }

    out
}

/// What Kern enforces whatever the rules say. Always the last section of the
/// instructions so a rule cannot be read as overriding it.
const KERN_GUARANTEES_TEXT: &str = "\n## Kern guarantees (fixed)\nThese hold regardless of any rule above and cannot be changed by one: work only inside your assigned worktree; never read, print or commit secrets; never push, force-push or rewrite history; Kern runs the checks and tests itself and reads the diff itself, so do not claim results you did not observe.\n";

pub(crate) fn build_agent_instructions(agent: &AgentDef, step_rules: &[String]) -> String {
    let base = builtin_prompt_for(&agent.id, agent.deliverable);
    let mut out = format!(
        "{base}\n\n# Role: {} ({})\n\n## Responsibility\n{}\n",
        agent.name, agent.id, agent.responsibility
    );
    // Narrower layers come later and win: agent, project, session, step.
    crate::team_workflow::write_rule_layers(
        &mut out,
        &[
            ("Rules", &agent.rules),
            (
                crate::team_workflow::PROJECT_RULES_TITLE,
                &agent.project_rules,
            ),
            (
                crate::team_workflow::SESSION_RULES_TITLE,
                &agent.session_rules,
            ),
            ("Rules for this step", step_rules),
        ],
    );
    out.push_str(KERN_GUARANTEES_TEXT);
    out
}

#[allow(clippy::too_many_arguments)]
fn build_agent_turn_prompt(
    feature: &store::Feature,
    agent: &AgentDef,
    repo: &Repository,
    brief_json: &str,
    previous_steps: &[store::FeatureStepRecord],
    findings: &[String],
    cycle: u32,
    plan_for_prompt: Option<&str>,
) -> String {
    let mut out = format!(
        "# Feature {} — {}\n\n{}\n\n# Repository\n- Name: {}\n- Stack: {}\n\n# Approved Brief\n```json\n{}\n```\n",
        feature.readable_id, feature.title, feature.description, repo.name, repo.stack, brief_json
    );

    let done_outputs: Vec<String> = previous_steps
        .iter()
        .filter(|s| s.status == StepStatus::Done)
        .filter_map(|s| {
            let output = s.output_json.as_deref()?;
            Some(format!("- {} (cycle {}): {output}", s.step_id, s.cycle))
        })
        .collect();
    if !done_outputs.is_empty() {
        out.push_str("\n# Previous Step Outputs\n");
        for line in done_outputs {
            out.push_str(&line);
            out.push('\n');
        }
    }

    if !findings.is_empty() {
        out.push_str(&format!(
            "\n# Failure Findings (Cycle {cycle})\nAddress every finding below:\n"
        ));
        for f in findings {
            out.push_str(&format!("- {f}\n"));
        }
    }
    // The Architect can only promise commands that Kern really runs.
    if !findings.is_empty() || agent.deliverable == Deliverable::Plan {
        out.push_str("\n# Checks de este repositorio\n");
        push_repo_commands(&mut out, repo);
    }

    if agent.deliverable == crate::workflow_model::Deliverable::Code
        && let Some(plan_text) = plan_for_prompt
    {
        out.push_str("\n# Plan de este repositorio\n");
        out.push_str(plan_text);
        out.push('\n');
    }

    out.push_str(&format!(
        "\nDeliverable expected: `{}`.",
        agent.deliverable.as_str()
    ));
    out
}

/// What the user asked to change in the plan, with the plan they were looking at.
async fn plan_changes_text(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<String>, EngineError> {
    let comments = shared.store.plan_comments(feature_id).await?;
    if comments.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    if let Some(plan) = shared.store.latest_feature_plan(feature_id).await? {
        out.push_str(&format!(
            "\n\n# Previous plan\n```json\n{}\n```\n",
            plan.plan_json
        ));
    }
    out.push_str("\n# Changes the user asked for in the plan\n");
    for comment in comments {
        out.push_str(&format!("- {comment}\n"));
    }
    Ok(Some(out))
}

fn later_step_ids(workflow: &Workflow, step_index: i64) -> Vec<&str> {
    workflow
        .steps
        .iter()
        .skip(usize::try_from(step_index).unwrap_or_default() + 1)
        .map(|step| step.id.as_str())
        .collect()
}

fn push_repo_commands(out: &mut String, repo: &Repository) {
    for (name, command) in [
        ("install", repo.commands.install.as_deref()),
        ("lint", repo.commands.lint.as_deref()),
        ("typecheck", repo.commands.typecheck.as_deref()),
        ("test", repo.commands.test.as_deref()),
        ("build", repo.commands.build.as_deref()),
        ("start", repo.commands.start.as_deref()),
        ("e2e", repo.commands.e2e.as_deref()),
    ] {
        if let Some(command) = command {
            out.push_str(&format!("- {name}: `{command}`\n"));
        }
    }
}

fn tool_command_text(input: &Value) -> Option<String> {
    if let Some(text) = input.as_str() {
        return Some(text.to_owned());
    }
    for key in ["command", "cmd", "input"] {
        if let Some(text) = input.get(key).and_then(Value::as_str) {
            return Some(text.to_owned());
        }
    }
    None
}

/// What Kern answers to one delegated command, as text for the Developer.
fn kern_note(command: &crate::delegated::KernCommand, response: &AgentRequestResponse) -> String {
    let exit = response
        .payload
        .as_ref()
        .and_then(|payload| payload.get("exitCode"))
        .and_then(Value::as_i64)
        .map(|code| format!(" (código de salida {code})"))
        .unwrap_or_default();
    format!(
        "`{}`{exit}:\n{}",
        command.command,
        response.text.as_deref().unwrap_or_default()
    )
}

/// Findings this repository has to fix. A finding is scoped to one repository only
/// when its first `|` field names a known one; free text can contain pipes too.
fn filter_findings_for_repo(
    findings: &[String],
    repo: &Repository,
    known: &[Repository],
) -> Vec<String> {
    findings
        .iter()
        .filter(|finding| {
            let mut parts = finding.splitn(3, '|');
            let (Some(target), Some(_), Some(_)) = (parts.next(), parts.next(), parts.next())
            else {
                return true;
            };
            let target = target.trim();
            target == repo.id
                || target == repo.name
                || !known
                    .iter()
                    .any(|item| target == item.id || target == item.name)
        })
        .cloned()
        .collect()
}

async fn repo_plan_text(
    shared: &EngineShared,
    feature_id: &str,
    repo: &Repository,
) -> Result<Option<String>, EngineError> {
    let Some(record) = shared.store.latest_feature_plan(feature_id).await? else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&record.plan_json) else {
        return Ok(None);
    };
    let Ok(plan) = crate::plan_schema::validate_plan_output(&value) else {
        return Ok(None);
    };
    let Some(entry) = crate::plan_schema::repo_plan(&plan, &repo.name, &repo.id) else {
        return Ok(None);
    };
    // Tasks are handed out one by one; a repair or a plain turn sees the repository plan.
    let mut without_tasks = entry.clone();
    without_tasks.tasks.clear();
    Ok(Some(serde_json::to_string_pretty(&without_tasks)?))
}

/// Findings of the most recent failure that no later run of the same step replaced.
fn collect_latest_findings(steps: &[store::FeatureStepRecord]) -> Vec<String> {
    newest_records(steps)
        .into_iter()
        .rev()
        .find(|s| s.status == StepStatus::Failed && s.findings_json.is_some())
        .and_then(|s| s.findings_json.as_deref())
        .and_then(|j| serde_json::from_str::<Vec<String>>(j).ok())
        .unwrap_or_default()
}

pub(crate) async fn emit_feature_event(
    shared: &EngineShared,
    feature_id: &str,
    kind: FeatureEventKind,
    payload: Value,
) -> Result<(), EngineError> {
    let safe_payload = shared.redactor.redact_json(&payload);
    let kind_str = match kind {
        FeatureEventKind::StepStarted => "step_started",
        FeatureEventKind::StepFinished => "step_finished",
        FeatureEventKind::StepFailed => "step_failed",
        FeatureEventKind::AgentEvent => "agent_event",
        FeatureEventKind::BriefVersion => "brief_version",
        FeatureEventKind::Delivery => "delivery",
        FeatureEventKind::Worktree => "worktree",
        FeatureEventKind::Setup => "setup",
        FeatureEventKind::Escalation => "escalation",
        FeatureEventKind::ReviewFix => "review_fix",
        FeatureEventKind::TaskSizePromoted => "task_size_promoted",
    };
    let rec = shared
        .store
        .append_feature_event(feature_id, kind_str, &safe_payload.to_string(), None)
        .await?;
    shared
        .events
        .publish(FeatureNotification::FeatureEvent(FeatureEventParams {
            feature_id: feature_id.to_owned(),
            seq: Some(rec.seq),
            kind,
            turn_id: None,
            payload: safe_payload,
        }));
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rules_go_from_the_agent_to_the_step_and_the_guarantees_stay_last() {
        let workflow = crate::workflow_validate::parse_and_validate_workflow(
            crate::builtin_templates::TEMPLATE_COMPLETO_YAML,
            None,
        )
        .unwrap();
        let mut agent = workflow
            .agents
            .into_iter()
            .find(|agent| agent.id == "developer")
            .unwrap();
        agent.rules = vec!["agent rule".to_owned()];
        agent.project_rules = vec!["project rule".to_owned()];
        agent.session_rules = vec!["session rule".to_owned()];
        let text = build_agent_instructions(&agent, &["step rule".to_owned()]);
        let at = |needle: &str| text.find(needle).unwrap();
        assert!(at("agent rule") < at("project rule"));
        assert!(at("project rule") < at("session rule"));
        assert!(at("session rule") < at("step rule"));
        assert!(at("step rule") < at("Kern guarantees"));
    }

    fn failed(
        index: i64,
        step: &str,
        cycle: u32,
        finished: &str,
        finding: &str,
    ) -> store::FeatureStepRecord {
        store::FeatureStepRecord {
            // Row ids are ULIDs: they sort by the time the run was created.
            id: finished.to_owned(),
            feature_id: "f".to_owned(),
            step_index: index,
            step_id: step.to_owned(),
            cycle,
            execution_key: String::new(),
            status: StepStatus::Failed,
            output_json: None,
            findings_json: Some(json!([finding]).to_string()),
            started_at: None,
            finished_at: Some(finished.to_owned()),
        }
    }

    #[test]
    fn latest_findings_follow_time_and_not_step_position() {
        let steps = [
            failed(3, "checks", 2, "2026-01-01T00:02:00.000Z", "api|lint|new"),
            failed(
                4,
                "functional_tests",
                1,
                "2026-01-01T00:01:00.000Z",
                "api|e2e|old",
            ),
        ];
        assert_eq!(collect_latest_findings(&steps), vec!["api|lint|new"]);
    }

    #[test]
    fn findings_are_scoped_only_by_a_known_repository() {
        let repo = |id: &str, name: &str| Repository {
            id: id.to_owned(),
            workspace_id: "w".to_owned(),
            name: name.to_owned(),
            path: "/tmp/repo".to_owned(),
            stack: store::RepoStack::Rust,
            package_manager: None,
            commands: store::RepoCommands::default(),
            port: None,
            env_files: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let known = [repo("r-api", "api"), repo("r-web", "web")];
        let findings = [
            "r-web|lint|broke".to_owned(),
            "el reviewer pide `a | b | c`".to_owned(),
        ];
        assert_eq!(
            filter_findings_for_repo(&findings, &known[0], &known),
            findings[1..].to_vec()
        );
        assert_eq!(
            filter_findings_for_repo(&findings, &known[1], &known).len(),
            2
        );
    }
}
