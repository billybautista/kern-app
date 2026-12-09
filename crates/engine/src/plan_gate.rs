//! The single approval of a normal task: its brief together with its plan, before
//! any agent can write. Everything it needs is in the database, so a restart in
//! the middle of the wait asks the same question.

use kern_core::{HumanTaskKind, HumanTaskOption, HumanTaskStatus};
use protocol::Brief;
use serde_json::{Value, json};
use store::{
    FeaturePlanRecord, NewHumanTask, PlanReviewRecord, StepStatus, StoreError, UpsertFeatureStep,
};
use tokio::sync::mpsc;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_runner::RunnerCommand;
use crate::plan_schema::{RepoPlan, TechnicalPlan};
use crate::setter::{ensure_brief_review_task, feature_to_summary, task_record_to_protocol};
use crate::step_planner::required_cycle_for_step;
use crate::workflow_model::{AgentPermission, ApprovalKind, Deliverable, Step, StepKind, Workflow};

pub const BRIEF_PLAN_STEP: &str = "brief_plan";

/// What the runner does after looking at the gate.
pub(crate) enum Gate {
    /// Something changed: look at the state again.
    Again,
    /// The feature was cancelled.
    Stop,
}

/// Steps that may run before the user approved: they only read.
pub(crate) fn runs_before_approval(workflow: &Workflow, step: &Step) -> bool {
    match &step.kind {
        StepKind::Agent { agent_id } => workflow.find_agent(agent_id).is_some_and(|agent| {
            agent.permissions == AgentPermission::Read && agent.deliverable != Deliverable::Review
        }),
        StepKind::Approval { .. } | StepKind::Kern { .. } => false,
    }
}

fn is_planner(workflow: &Workflow, step: &Step) -> bool {
    matches!(&step.kind, StepKind::Agent { agent_id }
        if workflow.find_agent(agent_id)
            .is_some_and(|agent| agent.deliverable == Deliverable::Plan))
}

/// What a change of brief must make the planner look at again.
fn scope(brief: &Brief) -> (Vec<&str>, Vec<&str>) {
    (
        brief
            .affected_repos
            .iter()
            .map(|repo| repo.repo.as_str())
            .collect(),
        brief
            .acceptance_criteria
            .iter()
            .map(|criterion| criterion.statement.as_str())
            .collect(),
    )
}

/// Without a planner the plan is the brief, plus what the user asked to change.
fn plan_from_brief(brief: &Brief, comments: &[String]) -> TechnicalPlan {
    TechnicalPlan {
        repos: brief
            .affected_repos
            .iter()
            .map(|affected| RepoPlan {
                repo: affected.repo.clone(),
                steps: affected.changes.iter().chain(comments).cloned().collect(),
                likely_files: Vec::new(),
                env_vars: Vec::new(),
                risks: Vec::new(),
                verification: Vec::new(),
                services: Vec::new(),
                tasks: Vec::new(),
            })
            .collect(),
        local_setup: Vec::new(),
        external_setup: Vec::new(),
    }
}

/// The planner steps of the workflow with the cycle each one is on.
async fn planners(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
) -> Result<Vec<(String, u32)>, EngineError> {
    let cycles = shared.store.get_step_cycles(feature_id).await?;
    Ok(workflow
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| is_planner(workflow, step))
        .map(|(index, step)| {
            let cycle = required_cycle_for_step(workflow, &cycles, index);
            (step.id.clone(), cycle)
        })
        .collect())
}

/// Runs the planners again; the latest plan stays and goes into their prompt.
async fn plan_again(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
) -> Result<(), EngineError> {
    for (step_id, cycle) in planners(shared, feature_id, workflow).await? {
        shared
            .store
            .restart_feature_step(feature_id, &step_id, cycle, "", None)
            .await?;
    }
    Ok(())
}

async fn wait(cmd_rx: &mut mpsc::Receiver<RunnerCommand>) -> Gate {
    match cmd_rx.recv().await {
        None | Some(RunnerCommand::Cancel) => Gate::Stop,
        Some(_) => Gate::Again,
    }
}

pub(crate) async fn advance(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Gate, EngineError> {
    let Some(record) = shared.store.get_feature_brief(feature_id, None).await? else {
        return Ok(wait(cmd_rx).await);
    };
    let brief: Brief = serde_json::from_str(&record.brief_json)?;
    if !brief.questions.is_empty() {
        ensure_brief_review_task(shared, feature_id).await?;
        return Ok(wait(cmd_rx).await);
    }
    let comments = shared.store.plan_comments(feature_id).await?;
    let comment_count = i64::try_from(comments.len()).unwrap_or(i64::MAX);
    let previous = shared.store.latest_plan_review(feature_id).await?;
    let has_planner = workflow.steps.iter().any(|step| is_planner(workflow, step));
    let brief_version = i64::from(record.version);

    // A brief that changed while the planner worked, before anything was shown.
    if previous.is_none() && record.version > 1 {
        let runs = shared.store.list_feature_steps(feature_id).await?;
        let outdated = workflow
            .steps
            .iter()
            .filter(|step| is_planner(workflow, step))
            .any(|step| {
                runs.iter().any(|run| {
                    run.step_id == step.id
                        && run.status == StepStatus::Done
                        && run
                            .started_at
                            .as_deref()
                            .is_some_and(|at| at < record.created_at.as_str())
                })
            });
        if outdated {
            plan_again(shared, feature_id, workflow).await?;
            return Ok(Gate::Again);
        }
    }

    if let Some(previous) = &previous
        && previous.brief_version != brief_version
        && has_planner
        && previous.comment_count == comment_count
    {
        let planned_for = u32::try_from(previous.brief_version).unwrap_or(0);
        let old = shared
            .store
            .get_feature_brief(feature_id, Some(planned_for))
            .await?
            .map(|old| serde_json::from_str::<Brief>(&old.brief_json))
            .transpose()?;
        if old.is_some_and(|old| scope(&old) != scope(&brief)) {
            // Planned first: a crash in between plans again instead of skipping it.
            plan_again(shared, feature_id, workflow).await?;
            shared
                .store
                .add_plan_review(
                    feature_id,
                    &PlanReviewRecord {
                        revision: previous.revision + 1,
                        brief_version,
                        comment_count,
                        plan_json: previous.plan_json.clone(),
                    },
                )
                .await?;
            return Ok(Gate::Again);
        }
    }

    let planned = shared.store.latest_feature_plan(feature_id).await?;
    let plan_json = match planned {
        Some(plan) if has_planner => plan.plan_json,
        _ if has_planner => "{}".to_owned(),
        _ => {
            let plan_json = shared
                .redactor
                .redact(&serde_json::to_string(&plan_from_brief(&brief, &comments))?);
            shared
                .store
                .save_feature_plan(&FeaturePlanRecord {
                    feature_id: feature_id.to_owned(),
                    step_id: BRIEF_PLAN_STEP.to_owned(),
                    cycle: 1,
                    plan_json: plan_json.clone(),
                    created_at: String::new(),
                })
                .await?;
            plan_json
        }
    };
    let revision = match previous {
        Some(previous)
            if previous.brief_version == brief_version
                && previous.comment_count == comment_count
                && previous.plan_json == plan_json =>
        {
            previous.revision
        }
        previous => {
            let revision = previous.map_or(1, |previous| previous.revision + 1);
            shared
                .store
                .add_plan_review(
                    feature_id,
                    &PlanReviewRecord {
                        revision,
                        brief_version,
                        comment_count,
                        plan_json: plan_json.clone(),
                    },
                )
                .await?;
            revision
        }
    };

    let key = format!("{BRIEF_PLAN_STEP}:{}:{revision}", record.version);
    let task = shared
        .store
        .find_task_by_logical_key(feature_id, &key)
        .await?
        .filter(|task| task.status != HumanTaskStatus::Cancelled);
    let Some(task) = task else {
        // An older pair can no longer be answered.
        if let Some(stale) = shared
            .store
            .find_pending_task(feature_id, BRIEF_PLAN_STEP)
            .await?
        {
            shared
                .store
                .cancel_human_task(&stale.id, Some(&shared.redactor))
                .await?;
        }
        let created = shared
            .store
            .create_human_task_with_key(
                NewHumanTask {
                    feature_id: feature_id.to_owned(),
                    step: BRIEF_PLAN_STEP.to_owned(),
                    kind: HumanTaskKind::Approval,
                    title: format!("Aprobar brief y plan (v{}, plan {revision})", record.version),
                    instructions_md: format!(
                        "## Brief v{}\n\n{}\n\n{}\n\n## Plan {revision}\n\n```json\n{plan_json}\n```",
                        record.version,
                        brief.summary,
                        brief
                            .acceptance_criteria
                            .iter()
                            .map(|criterion| format!("- {}: {}", criterion.id, criterion.statement))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    options: vec![
                        option("approve", "Aprobar brief y plan"),
                        option("revise_brief", "Cambiar el brief"),
                        option("revise_plan", "Cambiar el plan"),
                    ],
                    expected_response:
                        "approve, o revise_brief / revise_plan con el cambio en el texto.".to_owned(),
                },
                Some(&key),
                Some(&shared.redactor),
            )
            .await?;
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
        return Ok(Gate::Again);
    };
    if task.status == HumanTaskStatus::Pending {
        return Ok(wait(cmd_rx).await);
    }

    let response = task.response.unwrap_or_default();
    match response.selected_option.as_deref() {
        Some("approve") => {
            approve(
                shared,
                feature_id,
                workflow,
                record.version,
                revision,
                &task.id,
            )
            .await?;
        }
        Some("revise_plan") => {
            let text = response.text.unwrap_or_default();
            let planners = planners(shared, feature_id, workflow).await?;
            shared
                .store
                .request_plan_change(feature_id, &task.id, &text, &planners)
                .await?;
        }
        // The change to the brief was saved with the answer; the Setter takes it.
        _ => return Ok(wait(cmd_rx).await),
    }
    Ok(Gate::Again)
}

fn option(id: &str, label: &str) -> HumanTaskOption {
    HumanTaskOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    }
}

/// Approves the brief and marks the approvals this decision covers, with the plan
/// runs the review reads.
async fn approve(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    brief_version: u32,
    revision: i64,
    task_id: &str,
) -> Result<(), EngineError> {
    let cycles = shared.store.get_step_cycles(feature_id).await?;
    let runs = shared.store.list_feature_steps(feature_id).await?;
    let plan_runs: Vec<&str> = workflow
        .steps
        .iter()
        .filter(|step| is_planner(workflow, step))
        .filter_map(|step| {
            runs.iter()
                .filter(|run| run.step_id == step.id && run.status == StepStatus::Done)
                .max_by_key(|run| (&run.finished_at, &run.id))
                .map(|run| run.id.as_str())
        })
        .collect();
    let covered: Vec<UpsertFeatureStep> = workflow
        .steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| {
            let output: Value = match step.kind {
                StepKind::Approval {
                    approval: ApprovalKind::Brief,
                    ..
                } => json!({ "taskId": task_id, "briefVersion": brief_version }),
                StepKind::Approval {
                    approval: ApprovalKind::Plan,
                    ..
                } => json!({
                    "taskId": task_id,
                    "briefVersion": brief_version,
                    "planRevision": revision,
                    "planStepRuns": plan_runs,
                }),
                _ => return None,
            };
            Some(UpsertFeatureStep {
                feature_id: feature_id.to_owned(),
                step_index: i64::try_from(index).unwrap_or(0),
                step_id: step.id.clone(),
                cycle: required_cycle_for_step(workflow, &cycles, index),
                execution_key: String::new(),
                status: StepStatus::Done,
                output_json: Some(output.to_string()),
                findings_json: None,
            })
        })
        .collect();
    match shared
        .store
        .approve_brief_with_plan(feature_id, brief_version, &covered)
        .await
    {
        // The brief changed under the answer: the next look asks about the new pair.
        Ok(_) | Err(StoreError::BriefVersionStale(_)) => Ok(()),
        Err(err) => Err(err.into()),
    }
}
