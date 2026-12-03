//! Persisted checkout-guard helpers shared by the Setter and workflow agent steps.
//!
//! Captures `CheckoutSnapshot` for every git repository in the workspace and
//! persists the baseline in SQLite under `(feature_id, step_id, cycle)` before
//! any agent turn starts. Because the baseline is persisted with `INSERT OR IGNORE`
//! and only deleted after the step finishes cleanly, pauses, crashes, and restarts
//! mid-turn always compare against the original pre-turn snapshot.

use std::path::PathBuf;

use git::{CheckoutSnapshot, GitCli};
use serde::{Deserialize, Serialize};
use store::Repository;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RepoCheckoutBaseline {
    pub(crate) repo_name: String,
    pub(crate) repo_path: PathBuf,
    pub(crate) snapshot: CheckoutSnapshot,
}

/// Loads an already-persisted pre-step checkout baseline for `(feature_id, step_id, cycle)`
/// if one exists (e.g. after a pause or daemon restart); otherwise captures fresh snapshots
/// of every git repo in `repos` and persists them atomically.
pub(crate) async fn ensure_persisted_baselines(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repos: &[Repository],
) -> Result<Vec<RepoCheckoutBaseline>, EngineError> {
    if let Some(existing_json) = shared
        .store
        .get_checkout_snapshots(feature_id, step_id, cycle)
        .await?
        && let Ok(baselines) = serde_json::from_str::<Vec<RepoCheckoutBaseline>>(&existing_json)
    {
        return Ok(baselines);
    }

    let git_cli = GitCli::new(shared.git_config.clone());
    let mut captured = Vec::new();
    for repo in repos {
        let p = PathBuf::from(&repo.path);
        if p.join(".git").exists()
            && let Ok(snapshot) = CheckoutSnapshot::capture(&git_cli, &p).await
        {
            captured.push(RepoCheckoutBaseline {
                repo_name: repo.name.clone(),
                repo_path: p,
                snapshot,
            });
        }
    }

    let json = serde_json::to_string(&captured)?;
    let stored = shared
        .store
        .save_checkout_snapshots_if_absent(feature_id, step_id, cycle, &json)
        .await?;
    let baselines: Vec<RepoCheckoutBaseline> = serde_json::from_str(&stored)?;
    Ok(baselines)
}

/// Compares the current state of every repo checkout against `baselines` and returns
/// all changed `<repo>/<path-or-ref>` entries.
pub(crate) async fn verify_against_baselines(
    git_cli: &GitCli,
    baselines: &[RepoCheckoutBaseline],
) -> Vec<String> {
    let mut outside_changes = Vec::new();
    for entry in baselines {
        if let Ok(after_snap) = CheckoutSnapshot::capture(git_cli, &entry.repo_path).await {
            for changed_path in CheckoutSnapshot::diff(&entry.snapshot, &after_snap) {
                outside_changes.push(format!("{}/{changed_path}", entry.repo_name));
            }
        }
    }
    outside_changes
}

/// Checks any persisted baseline for `(feature_id, step_id, cycle)` against the current
/// checkouts. Returns an empty `Vec` if no baseline was persisted or no changes occurred.
pub(crate) async fn verify_persisted_baselines(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
) -> Result<Vec<String>, EngineError> {
    let Some(existing_json) = shared
        .store
        .get_checkout_snapshots(feature_id, step_id, cycle)
        .await?
    else {
        return Ok(Vec::new());
    };
    let baselines: Vec<RepoCheckoutBaseline> = serde_json::from_str(&existing_json)?;
    let git_cli = GitCli::new(shared.git_config.clone());
    Ok(verify_against_baselines(&git_cli, &baselines).await)
}

/// Deletes the persisted checkout baseline once the step finishes cleanly.
pub(crate) async fn clear_persisted_baselines(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
) -> Result<(), EngineError> {
    shared
        .store
        .delete_checkout_snapshots(feature_id, step_id, cycle)
        .await?;
    Ok(())
}

pub(crate) fn format_outside_writes_reason(outside_changes: &[String]) -> String {
    format!(
        "Se detectaron escrituras fuera del worktree en el checkout original del usuario: {}. La feature fue bloqueada por seguridad.",
        outside_changes.join(", ")
    )
}
