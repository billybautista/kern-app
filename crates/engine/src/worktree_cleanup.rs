//! Disk used by finished features.
//!
//! A completed feature loses what can be built again. Its worktree goes only
//! when a merged pull request holds its commit and nothing is left uncommitted.

use std::path::{Path, PathBuf};

use git::{
    CleanupResult, GhCli, GitCli, WorktreeInfo, WorktreeManager, discard_worktrees,
    remove_build_outputs, remove_merged_worktree, size_on_disk,
};
use protocol::{WorktreeStateInfo, WorktreeUsageInfo, WorktreesResult};
use store::{FeatureWorktreeRecord, WorktreeState};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

const COMPLETED: &str = "completed";

async fn kept_worktrees(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<FeatureWorktreeRecord>, EngineError> {
    Ok(shared
        .store
        .list_feature_worktrees(feature_id)
        .await?
        .into_iter()
        .filter(|item| item.state != WorktreeState::Removed && Path::new(&item.path).is_dir())
        .collect())
}

/// Removes the build folders of a completed feature. Does nothing otherwise, and
/// a folder that cannot be removed only leaves a warning.
pub(crate) async fn clean_completed(shared: &EngineShared, feature_id: &str) {
    // Reopening takes the same gate, so nothing starts working while we delete.
    let _gate = shared.lifecycle_gate(feature_id).await;
    let result: Result<(), EngineError> = async {
        if shared.store.get_feature(feature_id).await?.status != COMPLETED {
            return Ok(());
        }
        let git = GitCli::new(shared.git_config.clone());
        for worktree in kept_worktrees(shared, feature_id).await? {
            if let Err(err) = remove_build_outputs(&git, Path::new(&worktree.path)).await {
                tracing::warn!(feature_id = %feature_id, error = %err, "build cleanup failed");
            }
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::warn!(feature_id = %feature_id, error = %err, "cleanup failed");
    }
}

/// Removes the worktrees of a completed feature that are safe to lose.
async fn remove_delivered(shared: &EngineShared, feature_id: &str) -> Result<u32, EngineError> {
    let _gate = shared.lifecycle_gate(feature_id).await;
    let feature = shared.store.get_feature(feature_id).await?;
    if feature.status != COMPLETED {
        return Ok(0);
    }
    let workspace = shared.store.feature_workspace(feature_id).await?;
    let git = GitCli::new(shared.git_config.clone());
    let gh = GhCli::new(shared.git_config.clone());
    let mut removed = 0;
    for worktree in kept_worktrees(shared, feature_id).await? {
        let Some(repo) = workspace
            .repositories
            .iter()
            .find(|repo| repo.id == worktree.repo_id)
        else {
            continue;
        };
        match remove_merged_worktree(
            &git,
            &gh,
            Path::new(&repo.path),
            Path::new(&worktree.path),
            &worktree.branch,
        )
        .await
        {
            Ok(None) => {
                shared
                    .store
                    .update_feature_worktree_state(
                        feature_id,
                        &worktree.repo_id,
                        WorktreeState::Removed,
                    )
                    .await?;
                removed += 1;
            }
            Ok(Some(_)) => {}
            // Without an answer from GitHub the worktree stays.
            Err(err) => {
                tracing::warn!(feature_id = %feature_id, error = %err, "worktree kept");
            }
        }
    }
    Ok(removed)
}

/// Frees the worktrees of a feature that is going away. A worktree with
/// uncommitted changes stays on disk, as when a feature is cancelled.
pub(crate) async fn release(shared: &EngineShared, feature_id: &str) -> Result<u32, EngineError> {
    let _gate = shared.lifecycle_gate(feature_id).await;
    let workspace = shared.store.feature_workspace(feature_id).await?;
    let mut infos = Vec::new();
    for record in kept_worktrees(shared, feature_id).await? {
        if let Some(repo) = workspace
            .repositories
            .iter()
            .find(|repo| repo.id == record.repo_id)
        {
            infos.push(WorktreeInfo {
                repo_path: PathBuf::from(&repo.path),
                path: PathBuf::from(&record.path),
                branch: record.branch,
                base_branch: record.base_branch,
                base_sha: record.base_sha,
                manifest_fingerprint: record.manifest_fingerprint,
                installed: true,
            });
        }
    }
    if infos.is_empty() {
        return Ok(0);
    }
    let manager = WorktreeManager::new(shared.git_config.clone());
    let results = manager.cleanup_on_cancel(&infos).await?;
    Ok(results
        .iter()
        .filter(|(_, result)| matches!(result, CleanupResult::Removed))
        .count() as u32)
}

/// Cleans every completed feature of the workspace and returns how many
/// worktrees were removed.
pub(crate) async fn sweep(shared: &EngineShared, workspace_id: &str) -> Result<u32, EngineError> {
    let mut removed = 0;
    for feature in shared.store.list_features(workspace_id).await? {
        if feature.status == COMPLETED {
            clean_completed(shared, &feature.id).await;
            removed += remove_delivered(shared, &feature.id).await?;
        }
    }
    Ok(removed)
}

pub(crate) async fn list(
    shared: &EngineShared,
    workspace_id: &str,
) -> Result<WorktreesResult, EngineError> {
    let mut worktrees = Vec::new();
    for feature in shared.store.list_features(workspace_id).await? {
        let records = kept_worktrees(shared, &feature.id).await?;
        if records.is_empty() {
            continue;
        }
        let workspace = shared.store.feature_workspace(&feature.id).await?;
        for record in records {
            let path = PathBuf::from(&record.path);
            let size_bytes = tokio::task::spawn_blocking(move || size_on_disk(&path))
                .await
                .map_err(|err| EngineError::InvalidState(err.to_string()))?;
            let repo_name = workspace
                .repositories
                .iter()
                .find(|repo| repo.id == record.repo_id)
                .map(|repo| repo.name.clone())
                .unwrap_or_default();
            worktrees.push(WorktreeUsageInfo {
                feature_id: feature.id.clone(),
                readable_id: feature.readable_id.clone(),
                title: feature.title.clone(),
                status: crate::feature_summary::feature_to_summary(&feature).status,
                repo_id: record.repo_id,
                repo_name,
                path: record.path,
                branch: record.branch,
                state: match record.state {
                    WorktreeState::Active => WorktreeStateInfo::Active,
                    WorktreeState::Removed => WorktreeStateInfo::Removed,
                    WorktreeState::Kept => WorktreeStateInfo::Kept,
                },
                size_bytes,
            });
        }
    }
    worktrees.sort_by_key(|item| std::cmp::Reverse(item.size_bytes));
    Ok(WorktreesResult {
        total_bytes: worktrees.iter().map(|item| item.size_bytes).sum(),
        worktrees,
        removed: 0,
    })
}

/// Removes every worktree of a feature, with what was not committed. Only for a
/// session the user chose to delete.
pub(crate) async fn discard(shared: &EngineShared, feature_id: &str) -> Result<u32, EngineError> {
    let _gate = shared.lifecycle_gate(feature_id).await;
    let workspace = shared.store.feature_workspace(feature_id).await?;
    let mut infos = Vec::new();
    for record in shared.store.list_feature_worktrees(feature_id).await? {
        if record.state == WorktreeState::Removed {
            continue;
        }
        if let Some(repo) = workspace
            .repositories
            .iter()
            .find(|repo| repo.id == record.repo_id)
        {
            infos.push(WorktreeInfo {
                repo_path: PathBuf::from(&repo.path),
                path: PathBuf::from(&record.path),
                branch: record.branch,
                base_branch: record.base_branch,
                base_sha: record.base_sha,
                manifest_fingerprint: record.manifest_fingerprint,
                installed: true,
            });
        }
    }
    if infos.is_empty() {
        return Ok(0);
    }
    let removed = discard_worktrees(&GitCli::new(shared.git_config.clone()), &infos).await?;
    Ok(removed.len() as u32)
}
