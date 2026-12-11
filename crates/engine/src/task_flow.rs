//! Plan tasks seen from the engine: loading them for a repository, changing
//! their status and showing them to the clients.

use std::collections::HashMap;

use protocol::{
    FeatureSetTaskModelParams, FeatureSetTaskModelResult, FeatureTaskInfo, TaskSizeInfo,
    TaskStatusInfo,
};
use serde_json::{Value, json};
use store::{
    FeatureTaskRecord, FeatureTaskStatus, FeatureTaskUpdate, NewFeatureTask, NewFixTask,
    Repository, TaskModelChoice,
};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::plan_schema::{PlanTask, TaskSize};
use crate::task_models::{self, Effective, ModelRef, TaskModelState};
use crate::workflow_model::{AgentDef, AgentPermission, Deliverable, Step, StepKind, Workflow};

/// The tasks of one repository, in execution order, with their progress.
pub(crate) struct RepoTasks {
    /// The repository plan without its tasks: each task prompt carries only its own.
    pub plan_text: Option<String>,
    pub tasks: Vec<PlanTask>,
    pub rows: Vec<FeatureTaskRecord>,
}

impl RepoTasks {
    pub(crate) fn has_open_work(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row.status != FeatureTaskStatus::Done)
    }

    pub(crate) fn task_in_flight(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row.status == FeatureTaskStatus::Running)
    }
}

/// Reads the plan of the repository and keeps its task rows in step with it.
/// `None` when the plan has no tasks for this repository.
pub(crate) async fn load_repo_tasks(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    repo: &Repository,
) -> Result<Option<RepoTasks>, EngineError> {
    let Some(record) = shared.store.latest_feature_plan(feature_id).await? else {
        return Ok(None);
    };
    let Some(plan) = crate::evidence::plan_from_json(&record.plan_json) else {
        return Ok(None);
    };
    let Some(entry) = crate::plan_schema::repo_plan(&plan, &repo.name, &repo.id) else {
        return Ok(None);
    };
    if entry.tasks.is_empty() {
        return Ok(None);
    }
    let ordered = crate::plan_tasks::ordered_tasks(entry);
    let new_rows: Vec<NewFeatureTask> = ordered
        .iter()
        .map(|task| NewFeatureTask {
            task_id: task.id.clone(),
            title: task.title.clone(),
            size: task.size.as_str().to_owned(),
        })
        .collect();
    let key = crate::plan_tasks::plan_key(&record.step_id, record.cycle, entry);
    let rows = shared
        .store
        .sync_feature_tasks(feature_id, &repo.id, step_id, &key, &new_rows)
        .await?;
    let mut without_tasks = entry.clone();
    without_tasks.tasks.clear();
    Ok(Some(RepoTasks {
        plan_text: Some(serde_json::to_string_pretty(&without_tasks)?),
        tasks: ordered.into_iter().cloned().collect(),
        rows,
    }))
}

/// A finding and the prompt of the task that repairs it.
pub(crate) struct FixWork {
    pub finding_id: String,
    pub prompt: String,
}

/// Adds one task per finding to the repository and returns them as the Developer
/// runs them. `work` gets the finding and prompt of each task.
pub(crate) async fn add_finding_tasks(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    repo_id: &str,
    run_key: &str,
    findings: Vec<crate::review_flow::FindingTask>,
    work: &mut HashMap<String, FixWork>,
) -> Result<RepoTasks, EngineError> {
    let new_tasks: Vec<NewFixTask> = findings
        .iter()
        .map(|finding| NewFixTask {
            finding_id: finding.finding_id.clone(),
            task: NewFeatureTask {
                task_id: "review".to_owned(),
                title: finding.title.clone(),
                size: if finding.delicate {
                    TaskSize::Delicate
                } else {
                    TaskSize::Normal
                }
                .as_str()
                .to_owned(),
            },
        })
        .collect();
    let rows = shared
        .store
        .add_fix_tasks(feature_id, repo_id, step_id, run_key, &new_tasks)
        .await?;
    let mut tasks = Vec::with_capacity(rows.len());
    for (finding, row) in findings.into_iter().zip(&rows) {
        tasks.push(PlanTask {
            id: row.task_id.clone(),
            title: row.title.clone(),
            size: size_of(&row.size),
            files: Vec::new(),
            zone: Vec::new(),
            kind: None,
            risk: None,
            context: String::new(),
            depends_on: Vec::new(),
            criteria: Vec::new(),
            tests: Vec::new(),
        });
        work.insert(
            row.task_id.clone(),
            FixWork {
                finding_id: finding.finding_id,
                prompt: finding.prompt,
            },
        );
    }
    Ok(RepoTasks {
        plan_text: None,
        tasks,
        rows,
    })
}

/// The answers of a fix task, in the shape the step reads them back.
pub(crate) fn response_value(responses: &[crate::review_model::ParsedResponse]) -> Value {
    json!({
        "findingResponses": responses
            .iter()
            .map(|response| json!({
                "findingId": response.finding_id,
                "status": if response.fixed { "fixed" } else { "disputed" },
                "description": response.description,
                "reproductionTest": response.reproduction_test,
                "reproductionResult": response.reproduction_result,
            }))
            .collect::<Vec<_>>()
    })
}

/// Changes a task and tells the clients to refresh.
pub(crate) async fn set_task_status(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: &str,
    task_id: &str,
    update: FeatureTaskUpdate,
) -> Result<FeatureTaskRecord, EngineError> {
    let record = shared
        .store
        .update_feature_task(feature_id, repo_id, task_id, update)
        .await?;
    let feature = shared.store.get_feature(feature_id).await?;
    shared.events.publish(FeatureNotification::FeatureUpdated(
        crate::feature_summary::feature_to_summary(&feature),
    ));
    Ok(record)
}

/// The Developer step and agent that run the tasks of a repository.
fn developer_for<'a>(workflow: &'a Workflow, repo_name: &str) -> Option<(&'a Step, &'a AgentDef)> {
    workflow.steps.iter().find_map(|step| {
        let StepKind::Agent { agent_id } = &step.kind else {
            return None;
        };
        let agent = workflow.find_agent(agent_id)?;
        let covers = agent
            .repos
            .as_ref()
            .is_none_or(|repos| repos.iter().any(|name| name == repo_name));
        (agent.deliverable == Deliverable::Code
            && agent.permissions == AgentPermission::Write
            && covers)
            .then_some((step, agent))
    })
}

async fn feature_workflow(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<Workflow>, EngineError> {
    Ok(shared
        .store
        .get_feature_workflow(feature_id)
        .await?
        .and_then(|record| crate::workflow_model::stored_workflow(&record.model_json)))
}

pub(crate) fn size_of(raw: &str) -> TaskSize {
    match raw {
        "small" => TaskSize::Small,
        "delicate" => TaskSize::Delicate,
        _ => TaskSize::Normal,
    }
}

fn chosen_ref(provider: Option<&str>, model: Option<&str>) -> Option<ModelRef> {
    provider.map(|provider| ModelRef {
        provider: provider.to_owned(),
        model: model.map(str::to_owned),
    })
}

/// The model state a stored task row decides.
pub(crate) fn model_state(row: &FeatureTaskRecord) -> TaskModelState {
    TaskModelState {
        size: size_of(&row.size),
        chosen: chosen_ref(row.chosen_provider.as_deref(), row.chosen_model.as_deref()),
        escalated: row.escalated,
    }
}

/// The task row as it is now, and the model its next attempt uses.
pub(crate) async fn current_model(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: &str,
    task_id: &str,
    agent: &AgentDef,
) -> Result<(FeatureTaskRecord, Effective), EngineError> {
    let row = shared
        .store
        .get_feature_task(feature_id, repo_id, task_id)
        .await?;
    let effective = task_models::effective(agent, &model_state(&row));
    Ok((row, effective))
}

fn size_info(size: TaskSize) -> TaskSizeInfo {
    match size {
        TaskSize::Small => TaskSizeInfo::Small,
        TaskSize::Normal => TaskSizeInfo::Normal,
        TaskSize::Delicate => TaskSizeInfo::Delicate,
    }
}

struct TaskView<'a> {
    id: &'a str,
    step_id: &'a str,
    repo_id: &'a str,
    title: &'a str,
    state: TaskModelState,
    status: TaskStatusInfo,
    attempts: u32,
}

fn task_info(view: TaskView<'_>, agent: Option<&AgentDef>) -> FeatureTaskInfo {
    let effective = agent.map(|agent| task_models::effective(agent, &view.state));
    FeatureTaskInfo {
        id: view.id.to_owned(),
        step_id: view.step_id.to_owned(),
        repo_id: view.repo_id.to_owned(),
        title: view.title.to_owned(),
        size: size_info(view.state.size),
        status: view.status,
        provider: effective
            .as_ref()
            .map(|item| item.model.provider.clone())
            .unwrap_or_default(),
        model: effective.as_ref().and_then(|item| item.model.model.clone()),
        model_chosen: view.state.chosen.is_some(),
        attempts: view.attempts,
        escalated: effective.as_ref().is_some_and(|item| item.escalated),
    }
}

fn status_info(status: FeatureTaskStatus) -> TaskStatusInfo {
    match status {
        FeatureTaskStatus::Pending => TaskStatusInfo::Pending,
        FeatureTaskStatus::Running => TaskStatusInfo::Running,
        FeatureTaskStatus::Done => TaskStatusInfo::Done,
        FeatureTaskStatus::Failed => TaskStatusInfo::Failed,
    }
}

pub(crate) async fn feature_task_infos(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<FeatureTaskInfo>, EngineError> {
    let rows = shared.store.list_feature_tasks(feature_id).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let workflow = feature_workflow(shared, feature_id).await?;
    Ok(rows
        .iter()
        .map(|row| {
            let agent = workflow.as_ref().and_then(|workflow| {
                workflow.steps.iter().find_map(|step| match &step.kind {
                    StepKind::Agent { agent_id } if step.id == row.step_id => {
                        workflow.find_agent(agent_id)
                    }
                    _ => None,
                })
            });
            task_info(
                TaskView {
                    id: &row.task_id,
                    step_id: &row.step_id,
                    repo_id: &row.repo_id,
                    title: &row.title,
                    state: model_state(row),
                    status: status_info(row.status),
                    attempts: row.attempts,
                },
                agent,
            )
        })
        .collect())
}

/// The tasks of the latest plan, with what each one will use. They exist as
/// rows only once the Developer starts, so this reads the plan itself and puts
/// the progress and the choices of the user over it.
pub(crate) async fn planned_task_infos(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<FeatureTaskInfo>, EngineError> {
    let Some(record) = shared.store.latest_feature_plan(feature_id).await? else {
        return Ok(Vec::new());
    };
    let Some(plan) = crate::evidence::plan_from_json(&record.plan_json) else {
        return Ok(Vec::new());
    };
    let feature = shared.store.get_feature(feature_id).await?;
    let workspace = shared.store.feature_workspace(&feature.id).await?;
    let workflow = feature_workflow(shared, feature_id).await?;
    let rows = shared.store.list_feature_tasks(feature_id).await?;
    let choices = shared.store.list_task_model_choices(feature_id).await?;
    let mut out = Vec::new();
    for repo in &workspace.repositories {
        let Some(entry) = crate::plan_schema::repo_plan(&plan, &repo.name, &repo.id) else {
            continue;
        };
        if entry.tasks.is_empty() {
            continue;
        }
        let key = crate::plan_tasks::plan_key(&record.step_id, record.cycle, entry);
        let developer = workflow
            .as_ref()
            .and_then(|workflow| developer_for(workflow, &repo.name));
        let by_task: HashMap<&str, &FeatureTaskRecord> = rows
            .iter()
            .filter(|row| row.repo_id == repo.id && row.plan_key == key)
            .map(|row| (row.task_id.as_str(), row))
            .collect();
        for task in crate::plan_tasks::ordered_tasks(entry) {
            let row = by_task.get(task.id.as_str());
            let choice = choices
                .iter()
                .find(|item| {
                    item.repo_id == repo.id && item.task_id == task.id && item.plan_key == key
                })
                .map(|item| &item.choice);
            out.push(task_info(
                TaskView {
                    id: &task.id,
                    step_id: developer.map_or("", |(step, _)| step.id.as_str()),
                    repo_id: &repo.id,
                    title: &task.title,
                    state: TaskModelState {
                        size: task.size,
                        chosen: chosen_ref(
                            choice.map(|item| item.provider.as_str()),
                            choice.and_then(|item| item.model.as_deref()),
                        ),
                        escalated: row.is_some_and(|row| row.escalated),
                    },
                    status: row.map_or(TaskStatusInfo::Pending, |row| status_info(row.status)),
                    attempts: row.map_or(0, |row| row.attempts),
                },
                developer.map(|(_, agent)| agent),
            ));
        }
    }
    Ok(out)
}

/// Sets or clears the model of a task that has not finished. It works before
/// the plan is approved, when the task rows do not exist yet.
pub(crate) async fn set_task_model(
    shared: &EngineShared,
    params: FeatureSetTaskModelParams,
) -> Result<FeatureSetTaskModelResult, EngineError> {
    let FeatureSetTaskModelParams {
        feature_id,
        repo_id,
        task_id,
        provider,
        model,
    } = params;
    let model = model.map(|text| text.trim().to_owned());
    let choice = match (provider, model) {
        (None, None) => None,
        (None, Some(_)) => {
            return Err(EngineError::InvalidInput(
                "indicá el provider junto con el modelo".to_owned(),
            ));
        }
        (Some(provider), model) => {
            if shared.providers.get(&provider).is_none() {
                return Err(EngineError::InvalidInput(format!(
                    "el provider '{provider}' no está registrado en kernd"
                )));
            }
            Some(TaskModelChoice {
                provider,
                model: model.filter(|text| !text.is_empty()),
            })
        }
    };
    if let Some(run_key) = shared
        .store
        .fix_task_run_key(&feature_id, &repo_id, &task_id)
        .await?
    {
        return set_fix_task_model(shared, &feature_id, &repo_id, &task_id, &run_key, choice).await;
    }
    let feature = shared.store.get_feature(&feature_id).await?;
    let record = shared
        .store
        .latest_feature_plan(&feature_id)
        .await?
        .ok_or_else(|| EngineError::NotFound("la feature todavía no tiene un plan".to_owned()))?;
    let plan = crate::evidence::plan_from_json(&record.plan_json)
        .ok_or_else(|| EngineError::NotFound("la feature todavía no tiene un plan".to_owned()))?;
    let workspace = shared.store.feature_workspace(&feature.id).await?;
    let repo = workspace
        .repositories
        .iter()
        .find(|repo| repo.id == repo_id)
        .ok_or_else(|| EngineError::NotFound(format!("repositorio {repo_id}")))?;
    let entry = crate::plan_schema::repo_plan(&plan, &repo.name, &repo.id)
        .filter(|entry| entry.tasks.iter().any(|task| task.id == task_id))
        .ok_or_else(|| {
            EngineError::NotFound(format!(
                "la task '{task_id}' no está en el plan de '{}'",
                repo.name
            ))
        })?;
    let key = crate::plan_tasks::plan_key(&record.step_id, record.cycle, entry);
    let status = shared
        .store
        .set_task_model_choice(&feature_id, &repo.id, &task_id, &key, choice.as_ref())
        .await?;
    // A task that waits for a usage limit wakes up with its new model.
    shared.usage_limits.wake();
    publish_feature(shared, &feature_id).await?;

    let task = planned_task_infos(shared, &feature_id)
        .await?
        .into_iter()
        .find(|item| item.repo_id == repo.id && item.id == task_id)
        .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
    Ok(model_result(task, choice.is_some(), status))
}

async fn set_fix_task_model(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: &str,
    task_id: &str,
    run_key: &str,
    choice: Option<TaskModelChoice>,
) -> Result<FeatureSetTaskModelResult, EngineError> {
    let status = shared
        .store
        .set_task_model_choice(feature_id, repo_id, task_id, run_key, choice.as_ref())
        .await?;
    shared.usage_limits.wake();
    publish_feature(shared, feature_id).await?;
    let task = feature_task_infos(shared, feature_id)
        .await?
        .into_iter()
        .find(|item| item.repo_id == repo_id && item.id == task_id)
        .ok_or_else(|| EngineError::NotFound(format!("task {task_id}")))?;
    Ok(model_result(task, choice.is_some(), status))
}

async fn publish_feature(shared: &EngineShared, feature_id: &str) -> Result<(), EngineError> {
    let updated = shared.store.get_feature(feature_id).await?;
    shared.events.publish(FeatureNotification::FeatureUpdated(
        crate::feature_summary::feature_to_summary(&updated),
    ));
    Ok(())
}

fn model_result(
    task: FeatureTaskInfo,
    chosen: bool,
    status: Option<FeatureTaskStatus>,
) -> FeatureSetTaskModelResult {
    let applies_to_next_attempt = status == Some(FeatureTaskStatus::Running);
    let used = match &task.model {
        Some(model) => format!("{} ({model})", task.provider),
        None => task.provider.clone(),
    };
    let message = match (chosen, applies_to_next_attempt) {
        (false, true) => {
            "La task ya está en curso: volverá al modelo de su tamaño en el próximo intento."
                .to_owned()
        }
        (false, false) => "La task vuelve al modelo de su tamaño.".to_owned(),
        (true, true) => format!("La task ya está en curso: usará {used} en el próximo intento."),
        (true, false) => format!("La task usará {used} cuando empiece."),
    };
    FeatureSetTaskModelResult {
        task,
        applies_to_next_attempt,
        message,
    }
}
