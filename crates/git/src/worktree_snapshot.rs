//! A point of a worktree that can be compared with and gone back to, used to
//! check and undo the corrections an agent makes during a review.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use crate::error::GitError;
use crate::git_cli::GitCli;

/// Commit and files of a worktree, committed or not. Ignored files do not count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeSnapshot {
    pub head: String,
    pub tree: String,
}

/// The objects of the snapshot stay in the repository, unreferenced, so it can
/// be restored later. The index and the branches are not touched.
pub async fn snapshot_worktree(
    cli: &GitCli,
    worktree: &Path,
) -> Result<WorktreeSnapshot, GitError> {
    let head = cli
        .run(worktree, ["rev-parse", "HEAD"])
        .await?
        .stdout_lossy()
        .trim()
        .to_owned();
    let index = cli
        .run(worktree, ["rev-parse", "--git-path", "index"])
        .await?
        .stdout_lossy();
    let index = worktree.join(index.trim());

    let scratch = tempfile::tempdir()?;
    let scratch_index = scratch.path().join("index");
    // Same reasons as `content_version` for keeping the file times.
    if index.is_file() {
        std::fs::copy(&index, &scratch_index)?;
        std::fs::File::options()
            .write(true)
            .open(&scratch_index)?
            .set_modified(std::fs::metadata(&index)?.modified()?)?;
    }
    let env = BTreeMap::from([(
        "GIT_INDEX_FILE".to_owned(),
        scratch_index.to_string_lossy().into_owned(),
    )]);
    run_with(cli, worktree, &["add", "--all"], &env).await?;
    let tree = run_with(cli, worktree, &["write-tree"], &env)
        .await?
        .trim()
        .to_owned();
    Ok(WorktreeSnapshot { head, tree })
}

/// Paths that differ between two snapshots, relative to the worktree. A rename
/// shows as both of its paths.
pub async fn changed_paths(
    cli: &GitCli,
    worktree: &Path,
    before: &WorktreeSnapshot,
    after: &WorktreeSnapshot,
) -> Result<Vec<String>, GitError> {
    Ok(diff_entries(cli, worktree, &before.tree, &after.tree)
        .await?
        .into_iter()
        .map(|(_, path)| path)
        .collect())
}

/// Puts the files and the branch of the worktree back as the snapshot has them.
pub async fn restore_snapshot(
    cli: &GitCli,
    worktree: &Path,
    snapshot: &WorktreeSnapshot,
) -> Result<(), GitError> {
    let current = snapshot_worktree(cli, worktree).await?;
    if current.head != snapshot.head {
        cli.run(worktree, ["reset", "--mixed", "--quiet", &snapshot.head])
            .await?;
    }
    let entries = diff_entries(cli, worktree, &snapshot.tree, &current.tree).await?;
    // What was added goes first: it may sit where a deleted file has to come back.
    for (status, path) in &entries {
        if *status != 'A' {
            continue;
        }
        let relative = Path::new(path);
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(GitError::Parse(format!("unexpected path in diff: {path}")));
        }
        match std::fs::remove_file(worktree.join(relative)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    let source = format!("--source={}", snapshot.tree);
    for (status, path) in &entries {
        if *status == 'A' {
            continue;
        }
        let literal = format!(":(literal){path}");
        cli.run(worktree, ["restore", &source, "--worktree", "--", &literal])
            .await?;
    }
    Ok(())
}

async fn diff_entries(
    cli: &GitCli,
    worktree: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<(char, String)>, GitError> {
    let out = cli
        .run(
            worktree,
            [
                "diff-tree",
                "-r",
                "-z",
                "--no-renames",
                "--name-status",
                from,
                to,
            ],
        )
        .await?
        .stdout_lossy();
    let mut parts = out.split('\0').filter(|part| !part.is_empty());
    let mut entries = Vec::new();
    while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
        let status = status.chars().next().unwrap_or('M');
        entries.push((status, path.to_owned()));
    }
    Ok(entries)
}

async fn run_with(
    cli: &GitCli,
    worktree: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> Result<String, GitError> {
    let output = cli
        .run_raw_with_env(worktree, args.iter().copied(), env.clone())
        .await?;
    if output.success {
        return Ok(output.stdout_lossy());
    }
    Err(GitError::CommandFailed {
        args: args.join(" "),
        exit_code: output.exit_code,
        stderr: cli.config().redactor.redact(output.stderr_lossy().trim()),
    })
}
