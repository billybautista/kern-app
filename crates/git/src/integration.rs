//! The local branch where the finished tasks of a session meet, one at a time,
//! in its own worktree. The user's checkout and branches are never touched.

use std::path::Path;

use crate::error::GitError;
use crate::git_cli::GitCli;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged {
        sha: String,
    },
    /// Nothing was merged: the branch is as it was before.
    Conflict {
        files: Vec<String>,
    },
}

/// Creates the worktree of the integration branch, or leaves the one there is.
pub async fn ensure_integration_worktree(
    cli: &GitCli,
    repo_path: &Path,
    worktree: &Path,
    branch: &str,
    base: &str,
) -> Result<(), GitError> {
    if worktree.join(".git").exists() {
        return Ok(());
    }
    let target = worktree.to_string_lossy().into_owned();
    let existing = cli
        .run_raw(
            repo_path,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        )
        .await?
        .success;
    if existing {
        cli.run(repo_path, ["worktree", "add", &target, branch])
            .await?;
    } else {
        cli.run(repo_path, ["worktree", "add", "-b", branch, &target, base])
            .await?;
    }
    Ok(())
}

/// The files `task` changed since it left the integration branch.
pub async fn task_changed_files(
    cli: &GitCli,
    worktree: &Path,
    task: &str,
) -> Result<Vec<String>, GitError> {
    let range = format!("HEAD...{task}");
    let output = cli
        .run(worktree, ["diff", "--name-only", "--no-renames", &range])
        .await?;
    Ok(lines(&output.stdout_lossy()))
}

/// Merges one task. A conflict is aborted and reported with its files.
pub async fn merge_task(
    cli: &GitCli,
    worktree: &Path,
    task: &str,
) -> Result<MergeOutcome, GitError> {
    let merge = cli
        .run_raw(worktree, ["merge", "--no-ff", "--no-edit", task])
        .await?;
    if merge.success {
        let head = cli.run(worktree, ["rev-parse", "HEAD"]).await?;
        return Ok(MergeOutcome::Merged {
            sha: head.stdout_lossy().trim().to_owned(),
        });
    }
    let unmerged = cli
        .run(worktree, ["diff", "--name-only", "--diff-filter=U"])
        .await?;
    let files = lines(&unmerged.stdout_lossy());
    if files.is_empty() {
        return Err(GitError::CommandFailed {
            args: format!("merge {task}"),
            exit_code: merge.exit_code,
            stderr: merge.stderr_lossy().trim().to_owned(),
        });
    }
    cli.run(worktree, ["merge", "--abort"]).await?;
    Ok(MergeOutcome::Conflict { files })
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}
