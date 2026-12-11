//! The board of a thread: reads what each task recorded and places it.

use std::str::FromStr;

use kern_core::{
    BoardColumn, BoardStage, BoardWait, FeatureStatus, QueueWait, place_delivered, place_task,
};
use protocol::{
    BoardAgentInfo, BoardCard, BoardColumnInfo, BoardCrewMember, BoardCrewState, BoardResult,
    BoardWaitInfo, TaskStatusInfo,
};
use serde_json::Value;
use store::{Feature, FeatureTaskStatus};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::feature_summary::feature_to_summary;
use crate::work_queue::WorkKind;
use crate::workflow_model::{Deliverable, StepKind, Workflow};

/// Longest activity line on a card, in characters.
const ACTIVITY_CHARS: usize = 90;

/// The tasks of one thread, in the order they were created.
pub(crate) async fn thread_board(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<BoardResult, EngineError> {
    let thread = shared.store.get_thread(thread_id).await?;
    let mut cards = Vec::new();
    for feature_id in &thread.feature_ids {
        let feature = shared.store.get_feature(feature_id).await?;
        let status = FeatureStatus::from_str(&feature.status)
            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
        if status != FeatureStatus::Cancelled {
            cards.push(card(shared, thread.id.clone(), &feature, status).await?);
        }
    }
    Ok(BoardResult { cards })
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
        .and_then(|record| crate::workflow_model::stored_workflow(&record.model_json));
    let current_step = feature.current_step.as_deref();
    let started = feature.workflow_started_at.is_some();
    let sessions: Vec<String> = shared
        .store
        .list_agent_sessions(&feature.id)
        .await?
        .into_iter()
        .map(|session| session.step_id)
        .collect();
    let queue = queue_of(shared, &feature.id, started).await?;
    let stage = stage(workflow.as_ref(), current_step, started, &sessions);
    let placed = place_task(status, stage, queue);
    // A task delivered on its own is done when the user merges its pull requests.
    let deliveries = shared.store.list_feature_deliveries(&feature.id).await?;
    let per_task = status == FeatureStatus::Completed
        && crate::backlog_run::cover_of(shared, &feature.id)
            .await?
            .is_some_and(|cover| cover.per_task());
    let prs: Vec<_> = deliveries
        .iter()
        .filter(|delivery| per_task && delivery.pr_number.is_some())
        .collect();
    let placed = place_delivered(
        placed,
        prs.iter()
            .any(|delivery| delivery.stage == crate::pr_watch::OPEN),
        prs.iter()
            .any(|delivery| delivery.stage == crate::pr_watch::CLOSED),
    );
    let pr_urls = prs
        .iter()
        .filter_map(|delivery| delivery.pr_url.clone())
        .collect();
    let tasks = shared.store.list_feature_tasks(&feature.id).await?;
    let done = tasks
        .iter()
        .filter(|task| task.status == FeatureTaskStatus::Done)
        .count();
    let step_label = workflow.as_ref().and_then(|workflow| {
        let step = &workflow.steps[workflow.step_index(current_step?)?];
        Some(step.label(&workflow.agents))
    });
    // An agent works while the task runs on an agent step with nothing to wait for.
    let working = status == FeatureStatus::Running
        && placed.wait.is_none()
        && matches!(
            stage,
            BoardStage::Planning | BoardStage::Development | BoardStage::Review
        );
    let agents = match (working, workflow.as_ref(), current_step) {
        (true, Some(workflow), Some(step)) => {
            agents_at_work(shared, &feature.id, workflow, step).await?
        }
        _ => Vec::new(),
    };
    let crew = crew_of(workflow.as_ref(), status, current_step, started, working);
    let activity = if agents.is_empty() {
        None
    } else {
        shared
            .store
            .latest_agent_tool_event(&feature.id)
            .await?
            .and_then(|payload| serde_json::from_str::<Value>(&payload).ok())
            .and_then(|payload| activity_line(&payload))
            .map(|line| shared.redactor.redact(&line))
    };
    Ok(BoardCard {
        thread_id,
        feature: feature_to_summary(feature),
        column: match placed.column {
            BoardColumn::Backlog => BoardColumnInfo::Backlog,
            BoardColumn::Todo => BoardColumnInfo::Todo,
            BoardColumn::InProgress => BoardColumnInfo::InProgress,
            BoardColumn::Review => BoardColumnInfo::Review,
            BoardColumn::Done => BoardColumnInfo::Done,
        },
        waiting_for: placed.wait.map(|wait| match wait {
            BoardWait::User => BoardWaitInfo::User,
            BoardWait::Dependencies => BoardWaitInfo::Dependencies,
            BoardWait::DependencyBlocked => BoardWaitInfo::DependencyBlocked,
            BoardWait::Zone => BoardWaitInfo::Zone,
            BoardWait::AgentSlot => BoardWaitInfo::AgentSlot,
            BoardWait::HeavySlot => BoardWaitInfo::HeavySlot,
            BoardWait::UsageLimit => BoardWaitInfo::UsageLimit,
            BoardWait::Paused => BoardWaitInfo::Paused,
            BoardWait::Blocked => BoardWaitInfo::Blocked,
            BoardWait::Interrupted => BoardWaitInfo::Interrupted,
            BoardWait::Failed => BoardWaitInfo::Failed,
            BoardWait::Merge => BoardWaitInfo::Merge,
            BoardWait::PullRequestClosed => BoardWaitInfo::PullRequestClosed,
        }),
        step_label,
        agents,
        crew,
        activity,
        repo_ids: shared
            .store
            .list_feature_worktrees(&feature.id)
            .await?
            .into_iter()
            .map(|worktree| worktree.repo_id)
            .collect(),
        subtasks_done: u32::try_from(done).unwrap_or(u32::MAX),
        subtasks_total: u32::try_from(tasks.len()).unwrap_or(u32::MAX),
        pr_urls,
    })
}

/// The agents of the task's workflow in order, each with how far it is: the
/// steps before the current one are done, the current one works, waits or is
/// stuck, and the rest wait their turn.
fn crew_of(
    workflow: Option<&Workflow>,
    status: FeatureStatus,
    current_step: Option<&str>,
    started: bool,
    working: bool,
) -> Vec<BoardCrewMember> {
    let Some(workflow) = workflow else {
        return Vec::new();
    };
    let current = current_step.and_then(|step| workflow.step_index(step));
    workflow
        .steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| {
            let StepKind::Agent { agent_id } = &step.kind else {
                return None;
            };
            let agent = workflow.find_agent(agent_id)?;
            let state = if status == FeatureStatus::Completed {
                BoardCrewState::Done
            } else if !started {
                BoardCrewState::Waiting
            } else {
                match current {
                    Some(at) if index < at => BoardCrewState::Done,
                    Some(at) if index == at => match status {
                        FeatureStatus::Blocked | FeatureStatus::Failed => BoardCrewState::Stuck,
                        _ if working => BoardCrewState::Working,
                        _ => BoardCrewState::Waiting,
                    },
                    _ => BoardCrewState::Waiting,
                }
            };
            Some(BoardCrewMember {
                step_id: step.id.clone(),
                name: agent.name.clone(),
                provider: agent.provider.clone(),
                model: agent.model.clone(),
                state,
            })
        })
        .collect()
}

/// What the task waits for inside Kern: a usage limit, a place in the queue or,
/// for a task of a plan that has not started, what the scheduler holds it for.
async fn queue_of(
    shared: &EngineShared,
    feature_id: &str,
    started: bool,
) -> Result<Option<QueueWait>, EngineError> {
    if shared.usage_limits.waiting(feature_id).is_some() {
        return Ok(Some(QueueWait::UsageLimit));
    }
    if let Some(kind) = shared.work_queue.waiting_for(feature_id) {
        return Ok(Some(match kind {
            WorkKind::Agent => QueueWait::AgentSlot,
            WorkKind::Heavy => QueueWait::HeavySlot,
        }));
    }
    if started {
        return Ok(None);
    }
    Ok(
        match crate::backlog_run::plan_queue(shared, feature_id).await? {
            Some("dependencies") => Some(QueueWait::Dependencies),
            Some("blocked") => Some(QueueWait::DependencyBlocked),
            Some("zone") => Some(QueueWait::Zone),
            Some("concurrency") => Some(QueueWait::AgentSlot),
            Some("pending_decisions") => Some(QueueWait::Decisions),
            _ => None,
        },
    )
}

/// Who works on the current step: one developer per repository task that runs
/// now, with the model of its size, or the agent of the step.
async fn agents_at_work(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step_id: &str,
) -> Result<Vec<BoardAgentInfo>, EngineError> {
    let Some(step) = workflow.steps.iter().find(|step| step.id == step_id) else {
        return Ok(Vec::new());
    };
    let StepKind::Agent { agent_id } = &step.kind else {
        return Ok(Vec::new());
    };
    let Some(agent) = workflow.find_agent(agent_id) else {
        return Ok(Vec::new());
    };
    let running: Vec<BoardAgentInfo> = crate::task_flow::feature_task_infos(shared, feature_id)
        .await?
        .into_iter()
        .filter(|task| task.step_id == step_id && task.status == TaskStatusInfo::Running)
        .map(|task| BoardAgentInfo {
            role: agent.name.clone(),
            provider: task.provider,
            model: task.model,
            task: Some(task.title),
        })
        .collect();
    if !running.is_empty() {
        return Ok(running);
    }
    Ok(vec![BoardAgentInfo {
        role: agent.name.clone(),
        provider: agent.provider.clone(),
        model: agent.model.clone(),
        task: None,
    }])
}

/// One line for the last tool an agent started: its name and what it worked on.
/// Path parts an absolute path keeps on the card: the worktree's own location
/// says nothing to the user, the end of the path says which file.
const PATH_TAIL: usize = 3;

fn short_path(word: &str) -> String {
    if !word.starts_with('/') {
        return word.to_owned();
    }
    let parts: Vec<&str> = word.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() <= PATH_TAIL {
        return word.to_owned();
    }
    format!("…/{}", parts[parts.len() - PATH_TAIL..].join("/"))
}

fn activity_line(payload: &Value) -> Option<String> {
    let name = payload.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let input = payload.get("input");
    let detail = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
    ]
    .iter()
    .find_map(|key| input?.get(key)?.as_str())
    .map(|text| {
        text.split_whitespace()
            .map(short_path)
            .collect::<Vec<_>>()
            .join(" ")
    })
    .filter(|text| !text.is_empty());
    let line = match detail {
        Some(detail) => format!("{name}: {detail}"),
        None => name.to_owned(),
    };
    Some(if line.chars().count() > ACTIVITY_CHARS {
        let cut: String = line.chars().take(ACTIVITY_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        line
    })
}

/// The first step that does the work: the first agent that writes code or, in a
/// workflow without code, the first agent that delivers neither a brief nor a plan.
fn first_work_step(workflow: &Workflow) -> Option<usize> {
    let delivers = |step: &crate::workflow_model::Step, wanted: &dyn Fn(Deliverable) -> bool| {
        matches!(&step.kind, StepKind::Agent { agent_id }
            if workflow
                .find_agent(agent_id)
                .is_some_and(|agent| wanted(agent.deliverable)))
    };
    workflow
        .steps
        .iter()
        .position(|step| delivers(step, &|deliverable| deliverable == Deliverable::Code))
        .or_else(|| {
            workflow.steps.iter().position(|step| {
                delivers(step, &|deliverable| {
                    !matches!(deliverable, Deliverable::Brief | Deliverable::Plan)
                })
            })
        })
}

/// Where the workflow of a task is. Before the first work step it is planning;
/// on it without an agent session it is ready for a developer; up to the last
/// step that writes code it is in development; after it, in review. A workflow
/// that writes no code stays in development until it completes.
fn stage(
    workflow: Option<&Workflow>,
    current_step: Option<&str>,
    started: bool,
    session_steps: &[String],
) -> BoardStage {
    if !started {
        return BoardStage::NotTaken;
    }
    let Some(workflow) = workflow else {
        return BoardStage::Planning;
    };
    let Some(current) = current_step.and_then(|step| workflow.step_index(step)) else {
        return BoardStage::Planning;
    };
    let Some(first_work) = first_work_step(workflow) else {
        return BoardStage::Development;
    };
    if current < first_work {
        return BoardStage::Planning;
    }
    if current == first_work
        && !session_steps
            .iter()
            .any(|step| *step == workflow.steps[first_work].id)
    {
        return BoardStage::Ready;
    }
    let last_code = workflow.steps.iter().rposition(|step| {
        matches!(&step.kind, StepKind::Agent { agent_id }
            if workflow
                .find_agent(agent_id)
                .is_some_and(|agent| agent.deliverable == Deliverable::Code))
    });
    match last_code {
        Some(last_code) if current > last_code => BoardStage::Review,
        _ => BoardStage::Development,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::builtin_templates::find_builtin_template;
    use crate::workflow_parse::parse_workflow_yaml;
    use serde_json::json;

    fn template(id: &str) -> Workflow {
        let template = find_builtin_template(id).unwrap();
        parse_workflow_yaml(&template.yaml).unwrap().workflow
    }

    fn column(workflow: &Workflow, step: &str, sessions: &[&str]) -> BoardColumn {
        let sessions: Vec<String> = sessions.iter().map(|step| (*step).to_owned()).collect();
        place_task(
            FeatureStatus::Running,
            stage(Some(workflow), Some(step), true, &sessions),
            None,
        )
        .column
    }

    #[test]
    fn ac_2_each_step_of_completo_has_its_column() {
        let workflow = template("completo");
        for (step, sessions, expected) in [
            ("architect", &[][..], BoardColumn::Backlog),
            ("plan_approval", &["architect"][..], BoardColumn::Backlog),
            ("developer", &["architect"][..], BoardColumn::Todo),
            (
                "developer",
                &["architect", "developer"][..],
                BoardColumn::InProgress,
            ),
            ("reviewer", &["developer"][..], BoardColumn::Review),
            ("delivery_approval", &["developer"][..], BoardColumn::Review),
            ("pull_request", &["developer"][..], BoardColumn::Review),
        ] {
            assert_eq!(column(&workflow, step, sessions), expected, "{step}");
        }
        let done = place_task(
            FeatureStatus::Completed,
            stage(Some(&workflow), Some("reviewer"), true, &[]),
            None,
        );
        assert_eq!(done.column, BoardColumn::Done);
        assert_eq!(
            stage(Some(&workflow), Some("architect"), false, &[]),
            BoardStage::NotTaken
        );
    }

    fn crew_states(
        workflow: &Workflow,
        status: FeatureStatus,
        step: Option<&str>,
        started: bool,
        working: bool,
    ) -> Vec<(String, BoardCrewState)> {
        crew_of(Some(workflow), status, step, started, working)
            .into_iter()
            .map(|member| (member.step_id, member.state))
            .collect()
    }

    #[test]
    fn the_crew_shows_who_works_who_is_done_and_who_comes_next() {
        use BoardCrewState::{Done, Stuck, Waiting, Working};
        let workflow = template("completo");
        let steps = |states: [BoardCrewState; 3]| -> Vec<(String, BoardCrewState)> {
            ["architect", "developer", "reviewer"]
                .into_iter()
                .map(str::to_owned)
                .zip(states)
                .collect()
        };
        assert_eq!(
            crew_states(&workflow, FeatureStatus::Running, None, false, false),
            steps([Waiting, Waiting, Waiting]),
            "not started"
        );
        assert_eq!(
            crew_states(
                &workflow,
                FeatureStatus::Running,
                Some("architect"),
                true,
                true
            ),
            steps([Working, Waiting, Waiting])
        );
        assert_eq!(
            crew_states(
                &workflow,
                FeatureStatus::Running,
                Some("developer"),
                true,
                true
            ),
            steps([Done, Working, Waiting])
        );
        // Between agents (an approval) nobody works.
        assert_eq!(
            crew_states(
                &workflow,
                FeatureStatus::WaitingForUser,
                Some("plan_approval"),
                true,
                false
            ),
            steps([Done, Waiting, Waiting])
        );
        assert_eq!(
            crew_states(
                &workflow,
                FeatureStatus::Blocked,
                Some("developer"),
                true,
                false
            ),
            steps([Done, Stuck, Waiting])
        );
        assert_eq!(
            crew_states(
                &workflow,
                FeatureStatus::Completed,
                Some("reviewer"),
                true,
                false
            ),
            steps([Done, Done, Done])
        );
    }

    #[test]
    fn ac_3_a_finding_that_goes_back_to_the_developer_is_in_progress_again() {
        let workflow = template("completo");
        let sessions = ["architect", "developer", "reviewer"];
        assert_eq!(
            column(&workflow, "reviewer", &sessions),
            BoardColumn::Review
        );
        assert_eq!(
            column(&workflow, "developer", &sessions),
            BoardColumn::InProgress
        );
    }

    #[test]
    fn ac_4_a_workflow_without_code_never_reaches_review() {
        const READ_ONLY: &str = r"name: Leer
description: Solo lectura.
repos: setter
agents:
  - id: researcher
    name: Investigador
    provider: claude
    permissions: read
    responsibility: Responder la pregunta leyendo el código.
    deliverable: answer
steps:
  - id: researcher
    agent: researcher
";
        let workflow = parse_workflow_yaml(READ_ONLY).unwrap().workflow;
        let sessions: Vec<&str> = workflow.steps.iter().map(|step| step.id.as_str()).collect();
        for step in &workflow.steps {
            assert_ne!(
                column(&workflow, &step.id, &sessions),
                BoardColumn::Review,
                "{}",
                step.id
            );
        }
        let last = workflow.steps.last().unwrap().id.clone();
        assert_eq!(column(&workflow, &last, &sessions), BoardColumn::InProgress);
    }

    #[test]
    fn the_activity_line_names_the_tool_and_what_it_touched() {
        assert_eq!(
            activity_line(&json!({ "name": "Bash", "input": { "command": "pnpm   test\n" } })),
            Some("Bash: pnpm test".to_owned())
        );
        assert_eq!(
            activity_line(&json!({ "name": "Read", "input": {} })),
            Some("Read".to_owned())
        );
        let long =
            activity_line(&json!({ "name": "Edit", "input": { "file_path": "a".repeat(200) } }))
                .unwrap();
        assert_eq!(long.chars().count(), ACTIVITY_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(activity_line(&json!({ "input": {} })), None);
        assert_eq!(
            activity_line(&json!({
                "name": "Edit",
                "input": { "file_path": "/Users/me/.kern/worktrees/app/session-1/web/src/db/records.ts" }
            })),
            Some("Edit: …/src/db/records.ts".to_owned())
        );
        assert_eq!(
            activity_line(&json!({ "name": "Bash", "input": { "command": "cat /etc/hosts" } })),
            Some("Bash: cat /etc/hosts".to_owned())
        );
    }
}
