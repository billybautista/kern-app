//! Plan tasks seen from the engine: loading them for a repository, changing
//! their status and showing them to the clients.

use protocol::{FeatureTaskInfo, TaskSizeInfo, TaskStatusInfo};
use store::{FeatureTaskRecord, FeatureTaskStatus, FeatureTaskUpdate, NewFeatureTask, Repository};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::plan_schema::PlanTask;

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
        crate::setter::feature_to_summary(&feature),
    ));
    Ok(record)
}

pub(crate) async fn feature_task_infos(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<FeatureTaskInfo>, EngineError> {
    Ok(shared
        .store
        .list_feature_tasks(feature_id)
        .await?
        .into_iter()
        .map(|row| FeatureTaskInfo {
            id: row.task_id,
            step_id: row.step_id,
            repo_id: row.repo_id,
            title: row.title,
            size: match row.size.as_str() {
                "small" => TaskSizeInfo::Small,
                "delicate" => TaskSizeInfo::Delicate,
                _ => TaskSizeInfo::Normal,
            },
            status: match row.status {
                FeatureTaskStatus::Pending => TaskStatusInfo::Pending,
                FeatureTaskStatus::Running => TaskStatusInfo::Running,
                FeatureTaskStatus::Done => TaskStatusInfo::Done,
                FeatureTaskStatus::Failed => TaskStatusInfo::Failed,
            },
        })
        .collect())
}
