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

use crate::builtin_templates::builtin_prompt;
use crate::checkout_guard::{
    clear_persisted_baselines, ensure_persisted_baselines, format_outside_writes_reason,
    verify_against_baselines, verify_persisted_baselines,
};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::{CrashPoint, FeatureNotification, KernStepContext, KernStepRepo, StepResult};
use crate::review_flow::DeliveryFailure;
use crate::review_model::{
    UsageAccumulator, finding_responses_correction, finding_responses_schema,
    read_finding_responses,
};
use crate::setter::{
    SETTER_STEP, block_feature_with_keyed_technical_task, block_feature_with_technical_task,
    delivery_proposal_json, ensure_brief_review_task, feature_to_summary, run_setter_turn,
    task_record_to_protocol,
};
use crate::step_planner::{
    ExecutionCursorView, PlannerDecision, RepoTurnDisposition, delivery_revision_of,
    newest_records, plan_after_failure, plan_execution_cursor, plan_next_step,
    repo_turn_disposition,
};
use crate::workflow_model::{
    AgentDef, AgentPermission, ApprovalKind, Deliverable, KernStepKind, Step, StepKind, Workflow,
};

/// Text the adapters put in `TurnFailed` when the answer does not match the schema.
const SCHEMA_REJECTION: &str = "structured output failed schema validation";

#[derive(Debug)]
pub(crate) enum RunnerCommand {
    /// Wakes a wait. The runner reloads the task from SQLite.
    TaskResolved {
        #[allow(dead_code)]
        task_id: String,
    },
    /// Wakes a Setter revision. The accepted text is already stored.
    BriefMessage {
        #[allow(dead_code)]
        text: String,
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

        // Check if we are still in the pre-workflow / Setter phase.
        // Post-brief steps wait until `feature.start` has been recorded.
        let wf_record = shared.store.get_feature_workflow(feature_id).await?;
        let latest_brief = shared.store.get_feature_brief(feature_id, None).await?;
        let brief_approved = latest_brief
            .as_ref()
            .is_some_and(|b| b.approved_at.is_some());
        let workflow_started = feature.workflow_started_at.is_some();

        if wf_record.is_none() || !brief_approved || !workflow_started {
            if feature.status == "running" {
                // A durable adjustment is the source of truth, including after a restart
                // that lost the in-memory command.
                if let Some(pending) = shared.store.pending_brief_adjustment(feature_id).await? {
                    run_setter_turn(shared, feature_id, Some(pending.text), cmd_rx).await?;
                    continue;
                }
                if latest_brief.is_none() {
                    run_setter_turn(shared, feature_id, None, cmd_rx).await?;
                    continue;
                }
                // If a Setter adjustment turn crashed mid-flight, verify its persisted checkout baseline.
                if let Some(ref brief) = latest_brief {
                    let outside = verify_persisted_baselines(
                        shared,
                        feature_id,
                        SETTER_STEP,
                        brief.version + 1,
                    )
                    .await?;
                    if !outside.is_empty() {
                        let reason = format_outside_writes_reason(&outside);
                        block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason)
                            .await?;
                        return Ok(());
                    }
                }
            }
            if latest_brief
                .as_ref()
                .is_some_and(|brief| brief.approved_at.is_none())
            {
                ensure_brief_review_task(shared, feature_id).await?;
            }
            // Wait for brief adjustments, question answers, or workflow start signal.
            let Some(cmd) = cmd_rx.recv().await else {
                return Ok(());
            };
            match cmd {
                RunnerCommand::Cancel => return Ok(()),
                // Only wake-ups: answering `brief_questions` (or `brief` → revise) already
                // stored the text as a pending adjustment in the same transaction as the
                // answer (`respond_human_task_tx`), and `brief_message` stored it through
                // `accept_brief_adjustment`. The next loop turn reads it from SQLite.
                RunnerCommand::BriefMessage { text: _ }
                | RunnerCommand::TaskResolved { task_id: _ }
                | RunnerCommand::Pause
                | RunnerCommand::Resume => {}
            }
            continue;
        }

        // If waiting on the `"workflow"` Human Task (i.e. workflow applied, waiting for `feature.start`),
        // wait until `feature.start` resolves that task.
        if shared
            .store
            .find_pending_task(feature_id, crate::setter::WORKFLOW_STEP)
            .await?
            .is_some()
        {
            let Some(cmd) = cmd_rx.recv().await else {
                return Ok(());
            };
            if matches!(cmd, RunnerCommand::Cancel) {
                return Ok(());
            }
            continue;
        }

        let Some(wf_rec) = wf_record else {
            continue;
        };
        let workflow: Workflow = serde_json::from_str(&wf_rec.model_json)?;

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
                let outcome = match &step.kind {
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
                        emit_feature_event(
                            shared,
                            feature_id,
                            FeatureEventKind::StepFinished,
                            json!({ "stepId": step_id, "cycle": cycle }),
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
                        let receipt = shared
                            .store
                            .record_step_failure(
                                UpsertFeatureStep {
                                    feature_id: feature_id.to_owned(),
                                    step_index: step_idx_i64,
                                    step_id: step_id.clone(),
                                    cycle,
                                    execution_key: String::new(),
                                    status: StepStatus::Failed,
                                    output_json: None,
                                    findings_json: Some(findings_json),
                                },
                                action,
                                Some(&shared.redactor),
                            )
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
    let ws = shared.store.get_workspace(&feature.workspace_id).await?;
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
    let write_agent = agent_def.permissions == AgentPermission::Write && !scope.force_read_only;
    let is_repair_target = write_agent
        && (scope.validate_responses
            || ((execution_key.is_empty() || scope.delivery_revision > 0)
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

    let Some(provider) = shared.providers.get(&agent_def.provider) else {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!("Provider '{}' no registrado en kernd.", agent_def.provider),
        });
    };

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
    // Attempts and delivery runs reuse the cycle, and some providers restart their
    // request ids: an answer given in another run must not be reused.
    let run_suffix = if execution_key.is_empty() {
        String::new()
    } else {
        format!(":{execution_key}")
    };

    for (repo, wt_opt) in target_repos {
        let write = agent_def.permissions == AgentPermission::Write && !scope.force_read_only;
        let (working_dir, writable_roots, perm_mode) = if !write {
            let dir = wt_opt
                .as_ref()
                .map(|w| PathBuf::from(&w.path))
                .unwrap_or_else(|| PathBuf::from(&repo.path));
            (dir, Vec::new(), PermissionMode::ReadOnly)
        } else {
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
        };

        let instructions = build_agent_instructions(agent_def);
        let custom = scope.prompts_by_repo.get(&repo.id).cloned();
        let repair = if custom.is_none() && is_repair_target {
            crate::review_flow::repair_prompt_for_repo(
                shared,
                feature_id,
                workflow,
                &previous_steps,
                &repo.id,
                scope.require_reproduction,
                &scope.execution_key,
            )
            .await?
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
                &latest_findings,
                cycle,
            )
        });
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
        match repo_turn_disposition(Some(turn.status), write) {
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
            RepoTurnDisposition::BlockUncertain => {
                let _ = shared
                    .store
                    .update_repo_turn(
                        feature_id,
                        &step.id,
                        cycle,
                        &execution_key,
                        &repo.id,
                        RepoTurnUpdate::Uncertain,
                    )
                    .await?;
                // Block here, keyed per turn, so a repeated recovery reuses the same task
                // instead of piling up technical blocks.
                let reason = format!(
                    "El turno de escritura del repo '{}' en el paso '{}' (ciclo {cycle}) quedó con resultado incierto y no se reenvía.",
                    repo.name, step.id
                );
                let logical_key = format!("technical:{}:{cycle}:{}", step.id, repo.id);
                block_feature_with_keyed_technical_task(
                    shared,
                    feature_id,
                    &step.id,
                    &logical_key,
                    &reason,
                )
                .await?;
                return Ok(InternalStepOutcome::Cancelled);
            }
            RepoTurnDisposition::Start => {
                if let Some(halt) = persisted_halt(shared, feature_id).await? {
                    return Ok(halt);
                }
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
            }
        }

        let session_req = SessionRequest {
            role: agent_def.id.clone(),
            working_dir,
            writable_roots,
            permission_mode: perm_mode,
            env_policy: EnvPolicy::minimal(),
            env_overrides: Default::default(),
            instructions,
            output_schema: output_schema.clone(),
            model: agent_def.model.clone(),
            timeout: agents::DEFAULT_TURN_TIMEOUT,
            redactor: shared.redactor.clone(),
        };

        // Review and escalation open a new session. Other turns resume when the provider can.
        let session = if scope.fresh_session {
            provider.open_session(session_req.clone()).await?
        } else {
            match shared
                .store
                .get_agent_session(feature_id, &agent_def.id, &repo.id)
                .await?
            {
                Some(existing)
                    if existing.provider == agent_def.provider
                        && provider.capabilities().resume =>
                {
                    match provider
                        .resume_session(existing.session_id.clone(), session_req.clone())
                        .await
                    {
                        Ok(h) => h,
                        Err(_) => provider.open_session(session_req.clone()).await?,
                    }
                }
                _ => provider.open_session(session_req.clone()).await?,
            }
        };

        shared
            .store
            .upsert_agent_session(
                feature_id,
                &step.id,
                &agent_def.id,
                &repo.id,
                &agent_def.provider,
                &session.id,
                "open",
            )
            .await?;

        // A repair whose answer cannot be read gets one correction in the same session,
        // because its code changes may be right.
        let turn_started = std::time::Instant::now();
        let mut rejected: Option<(String, Option<Value>)> = None;
        let mut step_usage: Option<UsageAccumulator> = None;
        let (final_text, structured_output) = loop {
            let mut input = TurnInput::new(prompt);
            input.output_schema = output_schema.clone();
            let mut stream = match provider.start_turn(&session, input).await {
                Ok(stream) => stream,
                Err(err) => match rejected.take() {
                    Some(answer) => {
                        tracing::warn!(feature_id = %feature_id, error = %err, "correction turn did not start");
                        break answer;
                    }
                    None => return Err(err.into()),
                },
            };
            let _agent_turn = crate::engine_handle::AgentTurnGuard::start(
                std::sync::Arc::clone(&shared.agent_turns),
                feature_id,
            );

            let mut final_text = String::new();
            let mut structured_output: Option<Value> = None;
            let mut usage = UsageAccumulator::default();
            let mut schema_error: Option<String> = None;

            loop {
                tokio::select! {
                    maybe_cmd = cmd_rx.recv() => {
                        match maybe_cmd {
                            Some(RunnerCommand::Cancel) | None => {
                                let _ = provider.interrupt_turn(&session).await;
                                let _ = provider.close(session).await;
                                return Ok(InternalStepOutcome::Cancelled);
                            }
                            Some(RunnerCommand::Pause) => {
                                let _ = provider.interrupt_turn(&session).await;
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
                            Some(RunnerCommand::Resume | RunnerCommand::TaskResolved { .. } | RunnerCommand::BriefMessage { .. }) => {}
                        }
                    }
                    maybe_ev = stream.next() => {
                        let Some(item) = maybe_ev else {
                            break;
                        };
                        match item {
                            Ok(ev) => {
                                if let Ok(payload) = serde_json::to_value(&ev) {
                                    shared.events.publish(FeatureNotification::FeatureEvent(
                                        FeatureEventParams {
                                            feature_id: feature_id.to_owned(),
                                            seq: None,
                                            kind: FeatureEventKind::AgentEvent,
                                            payload: shared.redactor.redact_json(&payload),
                                        },
                                    ));
                                }
                                match ev {
                                    AgentEvent::Request {
                                        request_id,
                                        kind,
                                        title,
                                        details,
                                        payload: _,
                                    } => {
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
                                            provider
                                                .respond_to_request(
                                                    &session,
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

                                        match wait_for_task_resolution(shared, &task_id, cmd_rx).await? {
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
                                                provider
                                                    .respond_to_request(
                                                        &session,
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
                                                return Ok(InternalStepOutcome::Cancelled);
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
                                                    write,
                                                    &git_cli,
                                                    &baselines,
                                                )
                                                .await;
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
                                        if !ft.is_empty() {
                                            final_text = ft;
                                        }
                                        if so.is_some() {
                                            structured_output = so;
                                        }
                                        break;
                                    }
                                    AgentEvent::TurnFailed { message, .. }
                                        if rejected.is_none()
                                            && !repair_ids.is_empty()
                                            && message.contains(SCHEMA_REJECTION) =>
                                    {
                                        schema_error = Some(message);
                                        break;
                                    }
                                    AgentEvent::TurnFailed { message, .. } => {
                                        let outside =
                                            verify_against_baselines(&git_cli, &baselines).await;
                                        if !outside.is_empty() {
                                            return Ok(InternalStepOutcome::Blocked {
                                                reason: format_outside_writes_reason(&outside),
                                            });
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
                                        return Ok(InternalStepOutcome::Failed { findings });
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
                                    _ => {}
                                }
                            }
                            Err(err) => {
                                let outside = verify_against_baselines(&git_cli, &baselines).await;
                                if !outside.is_empty() {
                                    return Ok(InternalStepOutcome::Blocked {
                                        reason: format_outside_writes_reason(&outside),
                                    });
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
                                return Ok(InternalStepOutcome::Failed { findings });
                            }
                        }
                    }
                }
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

            match &mut step_usage {
                Some(total) => total.add_turn(&usage),
                None => step_usage = Some(usage),
            }
            if rejected.is_none() && !repair_ids.is_empty() {
                let problem = schema_error.or_else(|| {
                    read_finding_responses(
                        structured_output.as_ref(),
                        &final_text,
                        &repair_ids,
                        scope.require_reproduction,
                    )
                    .err()
                });
                if let Some(problem) = problem {
                    prompt = finding_responses_correction(
                        &problem,
                        &repair_ids,
                        scope.require_reproduction,
                    );
                    rejected = Some((final_text, structured_output));
                    continue;
                }
            }
            break (final_text, structured_output);
        };
        let usage = step_usage.unwrap_or_default();

        // After write-agent turns, re-run install if any manifest changed.
        if agent_def.permissions == AgentPermission::Write
            && let Some(wt_rec) = wt_opt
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
            if wt_manager
                .reinstall_if_manifests_changed(&mut wt_info, repo.commands.install.as_deref())
                .await?
            {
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
        shared
            .store
            .upsert_performance(&store::review_state::NewPerformance {
                feature_id: feature_id.to_owned(),
                execution_key: perf_key,
                run_key: execution_key.clone(),
                step_id: step.id.clone(),
                provider: agent_def.provider.clone(),
                model: agent_def.model.clone(),
                role: agent_def.id.clone(),
                repo_id: Some(repo.id.clone()),
                change_kind: crate::review_flow::change_kind_from_steps(&previous_steps),
                cycles: cycle,
                execution_ms: Some(elapsed_ms),
                input_tokens: usage.input_tokens.and_then(|n| i64::try_from(n).ok()),
                output_tokens: usage.output_tokens.and_then(|n| i64::try_from(n).ok()),
                cache_read_tokens: usage.cache_read_tokens.and_then(|n| i64::try_from(n).ok()),
                cache_write_tokens: usage.cache_write_tokens.and_then(|n| i64::try_from(n).ok()),
                cost_usd: usage.cost_usd,
            })
            .await?;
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

#[allow(clippy::too_many_arguments)]
async fn execute_approval_step(
    shared: &EngineShared,
    feature_id: &str,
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
    let mut logical_key = format!("approval:{}:{cycle}", step.id);
    if !execution_key.is_empty() {
        logical_key = format!("{logical_key}:{execution_key}");
    }
    let waited = if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
    {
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
        let workflow: Workflow = serde_json::from_str(&record.model_json)?;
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

async fn build_approval_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    approval: ApprovalKind,
    custom_title: Option<&str>,
    custom_instructions: Option<&str>,
    execution_key: &str,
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
            let ws = shared.store.get_workspace(&feature.workspace_id).await?;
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
                let pr_title = approved_title
                    .unwrap_or_else(|| format!("[{}] {}", feature.readable_id, feature.title));
                let pr_body = approved_body.unwrap_or_else(|| {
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
        ApprovalKind::Plan => Ok(NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.id.clone(),
            kind: HumanTaskKind::Approval,
            title: custom_title.unwrap_or("Aprobar plan técnico").to_owned(),
            instructions_md: custom_instructions
                .unwrap_or("Revisá el plan técnico generado antes de iniciar el desarrollo.")
                .to_owned(),
            options,
            expected_response: "Seleccioná approve o reject.".to_owned(),
        }),
        ApprovalKind::Brief => Ok(NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.id.clone(),
            kind: HumanTaskKind::Approval,
            title: custom_title.unwrap_or("Aprobar brief").to_owned(),
            instructions_md: custom_instructions
                .unwrap_or("Revisá y aprobá el brief.")
                .to_owned(),
            options,
            expected_response: "Seleccioná approve o reject.".to_owned(),
        }),
        ApprovalKind::Custom => Ok(NewHumanTask {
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
            execute_commit_step(shared, feature_id, step, cycle, execution_key).await
        }
        KernStepKind::PullRequest => {
            execute_pr_step(
                shared,
                feature_id,
                workflow,
                step,
                cycle,
                execution_key,
                cmd_rx,
            )
            .await
        }
        KernStepKind::ManualVerification => {
            crate::review_flow::execute_manual_step(
                shared,
                feature_id,
                workflow,
                step,
                cycle,
                execution_key,
                cmd_rx,
            )
            .await
        }
        KernStepKind::Checks | KernStepKind::FunctionalTests | KernStepKind::BrowserTests => {
            let feature = shared.store.get_feature(feature_id).await?;
            let ws = shared.store.get_workspace(&feature.workspace_id).await?;
            let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
            let repos: Vec<KernStepRepo> = worktrees
                .into_iter()
                .filter(|w| w.state == WorktreeState::Active)
                .filter_map(|w| {
                    let repo = ws.repositories.iter().find(|r| r.id == w.repo_id)?;
                    Some(KernStepRepo {
                        repo_id: repo.id.clone(),
                        repo_name: repo.name.clone(),
                        worktree_path: PathBuf::from(w.path),
                        branch: w.branch,
                        base_branch: w.base_branch,
                    })
                })
                .collect();

            let repo_ids: Vec<String> = repos.iter().map(|repo| repo.repo_id.clone()).collect();
            let ctx = KernStepContext {
                feature_id: feature_id.to_owned(),
                step_id: step.id.clone(),
                cycle,
                repos,
            };

            let result = shared.kern_runner.run(ctx, kern).await;
            let passed = matches!(result, StepResult::Passed { .. });
            for repo_id in &repo_ids {
                let _ = shared
                    .store
                    .set_gate_indicator(
                        feature_id,
                        repo_id,
                        cycle,
                        execution_key,
                        "verification",
                        passed,
                    )
                    .await;
            }
            match result {
                StepResult::Passed { output } => Ok(InternalStepOutcome::Passed { output }),
                StepResult::Failed { findings } => Ok(InternalStepOutcome::Failed { findings }),
                StepResult::Blocked { reason } => Ok(InternalStepOutcome::Blocked { reason }),
            }
        }
    }
}

async fn execute_commit_step(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    cycle: u32,
    execution_key: &str,
) -> Result<InternalStepOutcome, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.get_workspace(&feature.workspace_id).await?;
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
        if let Some(ref sha) = commit_sha {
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
    workflow: &Workflow,
    step: &Step,
    cycle: u32,
    execution_key: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.get_workspace(&feature.workspace_id).await?;
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    let delivery = Delivery::new(GitCli::new(shared.git_config.clone()));
    let step_key = if execution_key.is_empty() {
        format!("{}/{cycle}", step.id)
    } else {
        format!("{}/{cycle}/{execution_key}", step.id)
    };

    let revision_settled =
        crate::review_flow::is_revision_settled_for_execution(shared, feature_id, execution_key)
            .await?
            .is_some();
    let manual_items = crate::review_flow::collect_manual_items(shared, feature_id).await?;
    let notice = if manual_items.is_empty() || revision_settled {
        None
    } else {
        let ids = manual_items
            .iter()
            .map(|item| item.criterion_id.clone())
            .collect::<Vec<_>>();
        Some(git::render_do_not_merge_notice(&ids))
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
        let mut pr_body = planned
            .as_ref()
            .and_then(|d| d.pr_body.clone())
            .unwrap_or_else(|| format!("## {}\n\n{}", feature.title, feature.description));
        if let Some(notice) = &notice {
            pr_body = git::upsert_delimited_block(
                &pr_body,
                git::DO_NOT_MERGE_START,
                git::DO_NOT_MERGE_END,
                notice,
                true,
            );
        }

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
                stage: "pr_opened".to_owned(),
            })
            .await?;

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

    crate::review_flow::finish_pr_checklist(
        shared,
        feature_id,
        workflow,
        step,
        cycle,
        execution_key,
        &pr_records,
        &manual_items,
        cmd_rx,
    )
    .await
}

async fn persisted_halt(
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
    // write turn may already have edited its worktree, so it must never be resent.
    // Read turns have no effects and can be retried on resume.
    let update = if write {
        RepoTurnUpdate::Uncertain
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
            RunnerCommand::TaskResolved { .. }
            | RunnerCommand::Resume
            | RunnerCommand::BriefMessage { .. } => {}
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

fn build_agent_instructions(agent: &AgentDef) -> String {
    let base = match agent.deliverable {
        Deliverable::Review => crate::builtin_templates::PROMPT_REVIEWER_MD,
        Deliverable::Code | Deliverable::Tests => crate::builtin_templates::PROMPT_DEVELOPER_MD,
        Deliverable::Brief => crate::builtin_templates::PROMPT_SETTER_MD,
        Deliverable::Plan | Deliverable::Answer => builtin_prompt(&agent.id),
    };
    let mut out = format!(
        "{base}\n\n# Role: {} ({})\n\n## Responsibility\n{}\n",
        agent.name, agent.id, agent.responsibility
    );
    if !agent.rules.is_empty() {
        out.push_str("\n## Rules\n");
        for rule in &agent.rules {
            out.push_str(&format!("- {rule}\n"));
        }
    }
    out
}

fn build_agent_turn_prompt(
    feature: &store::Feature,
    agent: &AgentDef,
    repo: &Repository,
    brief_json: &str,
    previous_steps: &[store::FeatureStepRecord],
    findings: &[String],
    cycle: u32,
) -> String {
    let mut out = format!(
        "# Feature {} — {}\n\n{}\n\n# Repository\n- Name: {}\n- Stack: {}\n\n# Approved Brief\n```json\n{}\n```\n",
        feature.readable_id, feature.title, feature.description, repo.name, repo.stack, brief_json
    );

    let done_outputs: Vec<String> = previous_steps
        .iter()
        .filter(|s| s.status == StepStatus::Done && s.output_json.is_some())
        .map(|s| {
            format!(
                "- {} (cycle {}): {}",
                s.step_id,
                s.cycle,
                s.output_json.as_deref().unwrap_or("")
            )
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

    out.push_str(&format!(
        "\nDeliverable expected: `{}`.",
        agent.deliverable.as_str()
    ));
    out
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
        FeatureEventKind::Escalation => "escalation",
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
            payload: safe_payload,
        }));
    Ok(())
}
