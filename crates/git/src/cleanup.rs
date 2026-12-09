//! Cleanup of isolated worktrees on feature cancellation.

use std::path::PathBuf;

use crate::error::GitError;
use crate::git_cli::GitCli;
use crate::worktree::WorktreeInfo;

/// Outcome of cleaning up one worktree during cancellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupResult {
    Removed,
    Kept { reason: String },
}

/// Removes clean worktrees and preserves worktrees that have uncommitted changes.
///
/// For removed worktrees, the `kern/` branch is deleted only if it has no commits
/// ahead of `base_sha` and has not been pushed to `origin`.
pub async fn cleanup_worktrees_on_cancel(
    cli: &GitCli,
    worktrees: &[WorktreeInfo],
) -> Result<Vec<(PathBuf, CleanupResult)>, GitError> {
    let mut results = Vec::with_capacity(worktrees.len());

    for wt in worktrees {
        if !wt.path.exists() {
            results.push((wt.path.clone(), CleanupResult::Removed));
            continue;
        }

        let status = cli
            .run(
                &wt.path,
                ["status", "--porcelain=v2", "-z", "--untracked-files=all"],
            )
            .await?;
        if !status.stdout_bytes.is_empty() {
            results.push((
                wt.path.clone(),
                CleanupResult::Kept {
                    reason: "worktree has uncommitted changes".to_owned(),
                },
            ));
            continue;
        }

        // Check commits ahead of base_sha before removing the worktree.
        let ahead_range = format!("{}..HEAD", wt.base_sha);
        let ahead_out = cli
            .run_raw(&wt.path, ["rev-list", "--count", &ahead_range])
            .await?;
        let commits_ahead: u64 = if ahead_out.success {
            ahead_out.stdout_lossy().trim().parse().unwrap_or(1)
        } else {
            1
        };

        let is_pushed = is_branch_pushed(cli, &wt.repo_path, &wt.branch).await?;

        let path_str = wt.path.to_string_lossy().into_owned();
        cli.run(&wt.repo_path, ["worktree", "remove", &path_str])
            .await?;

        if wt.branch.starts_with("kern/") && commits_ahead == 0 && !is_pushed {
            // Safe to force-delete because we already verified zero commits ahead of base_sha
            // and the branch was never pushed; `branch -d` can reject when base_sha is ahead
            // of the user's local checkout HEAD.
            let _ = cli
                .run_raw(&wt.repo_path, ["branch", "-D", &wt.branch])
                .await;
        }

        results.push((wt.path.clone(), CleanupResult::Removed));
    }

    Ok(results)
}

async fn is_branch_pushed(
    cli: &GitCli,
    repo_path: &std::path::Path,
    branch: &str,
) -> Result<bool, GitError> {
    let has_origin = cli
        .run_raw(repo_path, ["remote", "get-url", "origin"])
        .await?
        .success;
    if !has_origin {
        return Ok(false);
    }
    let ref_name = format!("refs/heads/{branch}");
    let out = cli
        .run_raw(repo_path, ["ls-remote", "--heads", "origin", &ref_name])
        .await?;
    if !out.success {
        // Conservatively treat unreachable remote as pushed so we never discard user work.
        return Ok(true);
    }
    Ok(!out.stdout_lossy().trim().is_empty())
}

/// Removes worktrees with everything in them, uncommitted changes included. For
/// a session the user chose to delete, nothing of its work is kept on disk.
///
/// A `kern/` branch goes too unless it was pushed: what is on the remote is
/// not ours to delete. A worktree that is already gone is only pruned.
pub async fn discard_worktrees(
    cli: &GitCli,
    worktrees: &[WorktreeInfo],
) -> Result<Vec<PathBuf>, GitError> {
    let mut removed = Vec::with_capacity(worktrees.len());

    for wt in worktrees {
        if wt.path.exists() {
            let path_str = wt.path.to_string_lossy().into_owned();
            cli.run(&wt.repo_path, ["worktree", "remove", "--force", &path_str])
                .await?;
        } else {
            cli.run_raw(&wt.repo_path, ["worktree", "prune"]).await?;
        }
        if wt.branch.starts_with("kern/")
            && !is_branch_pushed(cli, &wt.repo_path, &wt.branch).await?
        {
            let _ = cli
                .run_raw(&wt.repo_path, ["branch", "-D", &wt.branch])
                .await;
        }
        removed.push(wt.path.clone());
    }

    Ok(removed)
}
