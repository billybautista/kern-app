//! Whether the worktrees of a plan's tasks would get everything the user has.
//!
//! The Coordinator and the Tech Lead read the user's checkout, but every task starts
//! from the base branch on `origin`. Code that is only staged, not committed or
//! not pushed is in the plan and missing from the worktrees, so the plan waits
//! until it is pushed or the user confirms anyway. And a task that was blocked
//! before it did anything starts again from the newest base.

use std::collections::BTreeSet;
use std::path::Path;

use git::GitCli;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

/// The repositories of the thread's plan whose checkout has such work. With a
/// plan that names its repositories only those are checked; otherwise every
/// repository of the project.
pub(crate) async fn local_work(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Vec<protocol::RepoLocalWork>, EngineError> {
    let repos = plan_repositories(shared, thread_id).await?;
    let cli = GitCli::new(shared.git_config.clone());
    let mut found = Vec::new();
    for repo in repos {
        match git::local_work(&cli, Path::new(&repo.path)).await {
            Ok(work) if !work.is_empty() => found.push(protocol::RepoLocalWork {
                repo_id: repo.id,
                repo: repo.name,
                branch: work.branch,
                base_branch: work.base_branch,
                commits_missing: work.commits_missing,
                uncommitted_files: u32::try_from(work.uncommitted_files).unwrap_or(u32::MAX),
            }),
            Ok(_) => {}
            // A repository git cannot read stops nothing here: the task that
            // needs it fails with its own reason.
            Err(err) => tracing::warn!(
                repo = %repo.name,
                error = %shared.redactor.redact(&err.to_string()),
                "could not compare the checkout with its base"
            ),
        }
    }
    Ok(found)
}

/// The repositories the tasks of the thread's plan work in: the ones its
/// tasks name, or every repository of the project when none is named.
pub(crate) async fn plan_repositories(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Vec<store::Repository>, EngineError> {
    let thread = shared.store.get_thread(thread_id).await?;
    let project = shared.store.get_project(&thread.project_id).await?;
    let mut repos = shared
        .store
        .list_repositories(&project.workspace_id)
        .await?;
    repos.retain(|repo| project.repo_ids.contains(&repo.id));
    let named: BTreeSet<String> = crate::thread_backlog::get(shared, thread_id)
        .await?
        .backlog
        .map(|backlog| {
            backlog
                .items
                .iter()
                .filter(|item| item.feature_id.is_none())
                .flat_map(|item| item.zones.iter().map(|zone| zone.repo.clone()))
                .collect()
        })
        .unwrap_or_default();
    if repos.iter().any(|repo| named.contains(&repo.name)) {
        repos.retain(|repo| named.contains(&repo.name));
    }
    Ok(repos)
}

/// Why the tasks cannot start yet, in Spanish, as the error of confirming.
pub(crate) fn local_work_reason(repos: &[protocol::RepoLocalWork]) -> String {
    let names: Vec<String> = repos
        .iter()
        .map(|repo| format!("{} ({})", repo.repo, repo.base_branch))
        .collect();
    format!(
        "hay trabajo en tu checkout que las tasks no van a recibir: {}. Commitealo y subilo, o confirmá igual",
        names.join(", ")
    )
}

/// Moves the worktrees of `feature_id` that have no work yet to the newest
/// base, so resuming a task blocked by a missing base (code not pushed yet)
/// picks up what the user pushed meanwhile. A worktree with work keeps its
/// base: merging the new one is the developer's job.
pub(crate) async fn refresh_untouched_worktrees(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<(), EngineError> {
    let cli = GitCli::new(shared.git_config.clone());
    for worktree in shared.store.list_feature_worktrees(feature_id).await? {
        if worktree.state != store::WorktreeState::Active {
            continue;
        }
        let moved = git::fast_forward_untouched(
            &cli,
            Path::new(&worktree.path),
            &worktree.base_branch,
            &worktree.base_sha,
        )
        .await;
        match moved {
            Ok(Some(base_sha)) => {
                shared
                    .store
                    .upsert_feature_worktree(store::UpsertFeatureWorktree {
                        feature_id: worktree.feature_id,
                        repo_id: worktree.repo_id,
                        path: worktree.path,
                        branch: worktree.branch,
                        base_branch: worktree.base_branch,
                        base_sha,
                        manifest_fingerprint: worktree.manifest_fingerprint,
                        state: worktree.state,
                    })
                    .await?;
            }
            Ok(None) => {}
            Err(err) => tracing::warn!(
                feature_id,
                error = %shared.redactor.redact(&err.to_string()),
                "could not bring a worktree to its newest base"
            ),
        }
    }
    Ok(())
}
