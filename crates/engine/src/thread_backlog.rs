//! The backlog of a session: saved after checking it, and read back with the
//! waves it can run in, given where each of its tasks is.

use std::str::FromStr;

use kern_core::{BacklogEntry, FeatureStatus, WorkState, Zone, plan_waves, validate_backlog};
use protocol::{
    Backlog, BacklogItem, TaskSizeInfo, ThreadBacklogResult, ThreadBacklogSaveParams,
    ThreadWavesResult,
};
use store::BacklogRecord;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

pub(crate) async fn get(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<ThreadBacklogResult, EngineError> {
    let branch = shared.store.thread_integration_branch(thread_id).await?;
    let backlog = match shared.store.latest_thread_backlog(thread_id).await? {
        Some(record) => Some(backlog(record, branch)?),
        None => None,
    };
    Ok(ThreadBacklogResult { backlog })
}

pub(crate) async fn save(
    shared: &EngineShared,
    params: ThreadBacklogSaveParams,
) -> Result<Backlog, EngineError> {
    let thread = shared.store.get_thread(&params.thread_id).await?;
    let project = shared.store.get_project(&thread.project_id).await?;
    let repos: Vec<String> = shared
        .store
        .list_repositories(&project.workspace_id)
        .await?
        .into_iter()
        .filter(|repo| project.repo_ids.contains(&repo.id))
        .map(|repo| repo.name)
        .collect();
    for item in &params.items {
        if item.title.trim().is_empty() {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' no tiene título",
                item.key
            )));
        }
        if let Some(zone) = item.zones.iter().find(|zone| !repos.contains(&zone.repo)) {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' toca '{}', que no es un repo del proyecto",
                item.key, zone.repo
            )));
        }
        if let Some(feature_id) = &item.feature_id
            && !thread.feature_ids.contains(feature_id)
        {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' apunta a una task de otra sesión",
                item.key
            )));
        }
    }
    let entries: Vec<BacklogEntry> = params
        .items
        .iter()
        .map(|item| entry(item, WorkState::Pending))
        .collect();
    validate_backlog(&entries).map_err(|err| EngineError::InvalidInput(err.to_string()))?;

    let items_json = shared
        .redactor
        .redact(&serde_json::to_string(&params.items)?);
    let record = shared
        .store
        .save_thread_backlog(&params.thread_id, &items_json)
        .await?;
    let branch = shared
        .store
        .thread_integration_branch(&params.thread_id)
        .await?;
    backlog(record, branch)
}

pub(crate) async fn waves(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<ThreadWavesResult, EngineError> {
    let Some(current) = get(shared, thread_id).await?.backlog else {
        return Ok(ThreadWavesResult::default());
    };
    let mut entries = Vec::with_capacity(current.items.len());
    for item in &current.items {
        let state = match &item.feature_id {
            Some(feature_id) => state_of(&shared.store.get_feature(feature_id).await?.status)?,
            None => WorkState::Pending,
        };
        entries.push(entry(item, state));
    }
    let plan = plan_waves(&entries).map_err(|err| EngineError::InvalidState(err.to_string()))?;
    Ok(ThreadWavesResult {
        waves: plan.waves,
        critical_path: plan.critical_path,
        held: plan.held,
    })
}

fn state_of(status: &str) -> Result<WorkState, EngineError> {
    let status = FeatureStatus::from_str(status)
        .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    Ok(match status {
        FeatureStatus::Completed => WorkState::Done,
        FeatureStatus::Blocked | FeatureStatus::Failed | FeatureStatus::Cancelled => {
            WorkState::Blocked
        }
        _ => WorkState::Pending,
    })
}

fn entry(item: &BacklogItem, state: WorkState) -> BacklogEntry {
    BacklogEntry {
        key: item.key.clone(),
        depends_on: item.depends_on.clone(),
        zones: item
            .zones
            .iter()
            .map(|zone| Zone {
                repo: zone.repo.clone(),
                paths: zone.paths.clone(),
            })
            .collect(),
        weight: match item.size {
            TaskSizeInfo::Small => 1,
            TaskSizeInfo::Normal => 2,
            TaskSizeInfo::Delicate => 3,
        },
        state,
    }
}

fn backlog(record: BacklogRecord, branch: Option<String>) -> Result<Backlog, EngineError> {
    Ok(Backlog {
        thread_id: record.thread_id,
        version: u32::try_from(record.version).unwrap_or(u32::MAX),
        items: serde_json::from_str(&record.items_json)?,
        created_at: record.created_at,
        approved_at: record.approved_at,
        integration_branch: branch,
    })
}
