//! The board of a thread or a project: reads what each task recorded and places it.

use std::str::FromStr;

use kern_core::{BoardColumn, BoardStage, BoardWait, FeatureStatus, QueueWait, place_task};
use protocol::{BoardCard, BoardColumnInfo, BoardResult, BoardWaitInfo};
use store::{Feature, FeatureTaskStatus, StepStatus, Thread};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::setter::{SETTER_STEP, feature_to_summary};
use crate::step_planner::post_brief_start_index;
use crate::work_queue::WorkKind;
use crate::workflow_model::{Deliverable, StepKind, Workflow};

pub(crate) async fn project_board(
    shared: &EngineShared,
    project_id: &str,
) -> Result<BoardResult, EngineError> {
    shared.store.get_project(project_id).await?;
    let mut cards = Vec::new();
    for thread in shared.store.list_threads(project_id, true).await? {
        add_thread_cards(shared, &thread, &mut cards).await?;
    }
    Ok(BoardResult { cards })
}

/// The tasks of one thread, in the order they were created.
pub(crate) async fn thread_board(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<BoardResult, EngineError> {
    let thread = shared.store.get_thread(thread_id).await?;
    let mut cards = Vec::new();
    add_thread_cards(shared, &thread, &mut cards).await?;
    Ok(BoardResult { cards })
}

async fn add_thread_cards(
    shared: &EngineShared,
    thread: &Thread,
    cards: &mut Vec<BoardCard>,
) -> Result<(), EngineError> {
    for feature_id in &thread.feature_ids {
        let feature = shared.store.get_feature(feature_id).await?;
        let status = FeatureStatus::from_str(&feature.status)
            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
        if status != FeatureStatus::Cancelled {
            cards.push(card(shared, thread.id.clone(), &feature, status).await?);
        }
    }
    Ok(())
}

async fn card(
    shared: &EngineShared,
    thread_id: String,
    feature: &Feature,
    status: FeatureStatus,
) -> Result<BoardCard, EngineError> {
    let workflow: Option<Workflow> = shared
        .store
        .get_feature_workflow(&feature.id)
        .await?
        .map(|record| serde_json::from_str(&record.model_json))
        .transpose()?;
    let current_step = feature.current_step.as_deref();
    let taken = feature.workflow_started_at.is_some()
        && work_began(shared, &feature.id, workflow.as_ref()).await?;
    let queue = if shared.usage_limits.waiting(&feature.id).is_some() {
        Some(QueueWait::UsageLimit)
    } else {
        shared
            .work_queue
            .waiting_for(&feature.id)
            .map(|kind| match kind {
                WorkKind::Agent => QueueWait::AgentSlot,
                WorkKind::Heavy => QueueWait::HeavySlot,
            })
    };
    let placed = place_task(status, stage(workflow.as_ref(), current_step, taken), queue);
    let tasks = shared.store.list_feature_tasks(&feature.id).await?;
    let done = tasks
        .iter()
        .filter(|task| task.status == FeatureTaskStatus::Done)
        .count();
    let step_label = workflow.as_ref().and_then(|workflow| {
        let step = &workflow.steps[workflow.step_index(current_step?)?];
        Some(step.label(&workflow.agents))
    });
    Ok(BoardCard {
        thread_id,
        feature: feature_to_summary(feature),
        column: match placed.column {
            BoardColumn::Todo => BoardColumnInfo::Todo,
            BoardColumn::InProgress => BoardColumnInfo::InProgress,
            BoardColumn::Review => BoardColumnInfo::Review,
            BoardColumn::Done => BoardColumnInfo::Done,
        },
        waiting_for: placed.wait.map(|wait| match wait {
            BoardWait::User => BoardWaitInfo::User,
            BoardWait::AgentSlot => BoardWaitInfo::AgentSlot,
            BoardWait::HeavySlot => BoardWaitInfo::HeavySlot,
            BoardWait::UsageLimit => BoardWaitInfo::UsageLimit,
            BoardWait::Paused => BoardWaitInfo::Paused,
            BoardWait::Blocked => BoardWaitInfo::Blocked,
            BoardWait::Interrupted => BoardWaitInfo::Interrupted,
            BoardWait::Failed => BoardWaitInfo::Failed,
        }),
        step_label,
        repo_ids: shared
            .store
            .list_feature_worktrees(&feature.id)
            .await?
            .into_iter()
            .map(|worktree| worktree.repo_id)
            .collect(),
        subtasks_done: u32::try_from(done).unwrap_or(u32::MAX),
        subtasks_total: u32::try_from(tasks.len()).unwrap_or(u32::MAX),
    })
}

/// Whether a step after the brief has an agent or finished. Until then an approved task
/// is still waiting for someone to take it.
async fn work_began(
    shared: &EngineShared,
    feature_id: &str,
    workflow: Option<&Workflow>,
) -> Result<bool, EngineError> {
    let sessions = shared.store.list_agent_sessions(feature_id).await?;
    if sessions
        .iter()
        .any(|session| session.step_id != SETTER_STEP)
    {
        return Ok(true);
    }
    let Some(workflow) = workflow else {
        return Ok(false);
    };
    let first = post_brief_start_index(workflow);
    let steps = shared.store.list_feature_steps(feature_id).await?;
    Ok(steps.iter().any(|step| {
        step.status == StepStatus::Done
            && workflow
                .step_index(&step.step_id)
                .is_some_and(|index| index >= first)
    }))
}

/// Review starts after the last step that writes code. A workflow that writes no code
/// stays in development until it completes.
fn stage(workflow: Option<&Workflow>, current_step: Option<&str>, taken: bool) -> BoardStage {
    if !taken {
        return BoardStage::NotTaken;
    }
    let position = workflow.and_then(|workflow| {
        let current = workflow.step_index(current_step?)?;
        let last_code = workflow.steps.iter().rposition(|step| {
            matches!(&step.kind, StepKind::Agent { agent_id }
                if workflow
                    .find_agent(agent_id)
                    .is_some_and(|agent| agent.deliverable == Deliverable::Code))
        })?;
        Some((current, last_code))
    });
    match position {
        Some((current, last_code)) if current > last_code => BoardStage::Review,
        _ => BoardStage::Development,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::builtin_templates::find_builtin_template;
    use crate::workflow_parse::parse_workflow_yaml;

    fn template(id: &str) -> Workflow {
        let template = find_builtin_template(id).unwrap();
        parse_workflow_yaml(&template.yaml).unwrap().workflow
    }

    #[test]
    fn the_stage_follows_the_last_step_that_writes_code() {
        let workflow = template("completo");
        for (step, expected) in [
            ("architect", BoardStage::Development),
            ("plan_approval", BoardStage::Development),
            ("developer", BoardStage::Development),
            ("checks", BoardStage::Review),
            ("reviewer", BoardStage::Review),
            ("delivery_approval", BoardStage::Review),
            ("manual_verification", BoardStage::Review),
        ] {
            assert_eq!(stage(Some(&workflow), Some(step), true), expected, "{step}");
        }
        assert_eq!(
            stage(Some(&workflow), Some("architect"), false),
            BoardStage::NotTaken
        );
    }

    #[test]
    fn a_workflow_without_code_never_reaches_review() {
        let workflow = template("investigar");
        let last = workflow.steps.last().unwrap().id.clone();
        assert_eq!(
            stage(Some(&workflow), Some(&last), true),
            BoardStage::Development
        );
    }
}
