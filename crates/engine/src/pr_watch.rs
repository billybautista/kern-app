//! The pull requests of tasks delivered on their own: the review another dev
//! leaves on each one, and the user's merge that makes the task done.
//!
//! A task delivered on its own completes when its pull request opens; it stays
//! in review on the board until the user merges it. Kern looks at GitHub for
//! those pull requests from time to time.

use std::path::Path;

use git::GhCli;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::workflow_model::{Deliverable, Workflow};

/// A delivery whose pull request waits for the user.
pub const OPEN: &str = "pr_opened";
/// The user merged it: the task is done.
pub const MERGED: &str = "merged";
/// It was closed without merging.
pub const CLOSED: &str = "pr_closed";

/// Leaves on the pull request what the reviewer of the task found. Best
/// effort: a comment that fails to post does not stop the delivery.
pub(crate) async fn post_review(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: &str,
    repo_path: &Path,
    number: u64,
) {
    let posted = async {
        let body = review_text(shared, feature_id, repo_id).await?;
        GhCli::new(shared.git_config.clone())
            .comment_pr(repo_path, number, &shared.redactor.redact(&body))
            .await?;
        Ok::<(), EngineError>(())
    }
    .await;
    if let Err(err) = posted {
        tracing::warn!(
            error = %shared.redactor.redact(&err.to_string()),
            "could not post the review on the pull request"
        );
    }
}

async fn review_text(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: &str,
) -> Result<String, EngineError> {
    let workflow: Option<Workflow> = shared
        .store
        .get_feature_workflow(feature_id)
        .await?
        .and_then(|record| crate::workflow_model::stored_workflow(&record.model_json));
    let reviewer = workflow
        .as_ref()
        .and_then(|workflow| {
            workflow
                .agents
                .iter()
                .find(|agent| agent.deliverable == Deliverable::Review)
        })
        .map(|agent| agent.name.clone());
    let findings: Vec<_> = shared
        .store
        .list_findings(feature_id)
        .await?
        .into_iter()
        .filter(|finding| finding.repo_id == repo_id)
        .collect();
    let mut text = match &reviewer {
        Some(name) => format!("## Review by {name}\n\n"),
        None => "## Review\n\n".to_owned(),
    };
    if findings.is_empty() {
        text.push_str("No findings: the change does what the task asks.");
    } else {
        text.push_str("Findings, fixed by the developer before this pull request opened:\n");
        for finding in &findings {
            text.push_str(&format!(
                "\n- **{}** `{}`: {}",
                finding.category, finding.file_path, finding.title_normalized
            ));
        }
    }
    Ok(text)
}

/// Looks at GitHub for the open pull requests of tasks delivered on their own.
/// A merged one makes its task done and moves the pull requests stacked on it
/// to its base; a closed one leaves the task in review with that reason.
///
/// Returns how many changed.
pub async fn check_pull_requests(shared: &EngineShared) -> Result<usize, EngineError> {
    let gh = GhCli::new(shared.git_config.clone());
    let mut changed = 0;
    for delivery in shared.store.list_open_pr_deliveries().await? {
        let Some(number) = delivery.pr_number else {
            continue;
        };
        let Some(cover) = crate::backlog_run::cover_of(shared, &delivery.feature_id).await? else {
            continue;
        };
        if !cover.per_task() {
            continue;
        }
        let workspace = shared.store.feature_workspace(&delivery.feature_id).await?;
        let Some(repo) = workspace
            .repositories
            .iter()
            .find(|repo| repo.id == delivery.repo_id)
        else {
            continue;
        };
        let repo_path = Path::new(&repo.path);
        let (state, base) = match gh.pr_state(repo_path, number).await {
            Ok(found) => found,
            Err(err) => {
                tracing::warn!(
                    error = %shared.redactor.redact(&err.to_string()),
                    "could not read the state of a pull request"
                );
                continue;
            }
        };
        match state.as_str() {
            "MERGED" => {
                shared
                    .store
                    .set_delivery_stage(&delivery.id, MERGED)
                    .await?;
                restack(
                    shared,
                    &gh,
                    &delivery.feature_id,
                    &repo.id,
                    repo_path,
                    &base,
                )
                .await?;
                changed += 1;
                shared.events.publish(FeatureNotification::DeliveryChanged {
                    feature_id: delivery.feature_id.clone(),
                });
            }
            "CLOSED" => {
                shared
                    .store
                    .set_delivery_stage(&delivery.id, CLOSED)
                    .await?;
                changed += 1;
                shared.events.publish(FeatureNotification::DeliveryChanged {
                    feature_id: delivery.feature_id.clone(),
                });
            }
            _ => {}
        }
    }
    if changed > 0 {
        shared
            .events
            .publish(FeatureNotification::ThreadPlanChanged);
    }
    Ok(changed)
}

/// The pull requests that targeted the branch of a merged task now target the
/// base it merged into.
async fn restack(
    shared: &EngineShared,
    gh: &GhCli,
    merged_feature: &str,
    repo_id: &str,
    repo_path: &Path,
    base: &str,
) -> Result<(), EngineError> {
    let Some(branch) = shared
        .store
        .list_feature_worktrees(merged_feature)
        .await?
        .into_iter()
        .find(|worktree| worktree.repo_id == repo_id)
        .map(|worktree| worktree.branch)
    else {
        return Ok(());
    };
    for delivery in shared.store.list_open_pr_deliveries().await? {
        if delivery.repo_id != repo_id || delivery.feature_id == merged_feature {
            continue;
        }
        let Some(number) = delivery.pr_number else {
            continue;
        };
        let stacked = shared
            .store
            .list_feature_worktrees(&delivery.feature_id)
            .await?
            .into_iter()
            .any(|worktree| worktree.repo_id == repo_id && worktree.base_branch == branch);
        if stacked && let Err(err) = gh.retarget_pr(repo_path, number, base).await {
            tracing::warn!(
                error = %shared.redactor.redact(&err.to_string()),
                "could not move a stacked pull request to its base"
            );
        }
    }
    Ok(())
}
