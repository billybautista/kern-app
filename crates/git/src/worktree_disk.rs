//! What a worktree takes on disk, what of it can be built again, and whether it
//! can be removed without losing work.

use std::path::{Path, PathBuf};

use crate::error::GitError;
use crate::gh_cli::GhCli;
use crate::git_cli::GitCli;

/// Folders that only hold build results. A folder is removed only when its name
/// is here and git ignores it. Installed dependencies are not build results.
pub const BUILD_OUTPUT_DIRS: &[&str] = &[
    "target",
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".vite",
    ".parcel-cache",
    ".gradle",
    "DerivedData",
    "__pycache__",
    ".pytest_cache",
];

/// The build folders of a worktree that git ignores and tracks nothing of.
pub async fn build_outputs(cli: &GitCli, worktree: &Path) -> Result<Vec<PathBuf>, GitError> {
    let listed = cli
        .run(
            worktree,
            [
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
        )
        .await?
        .stdout_lossy();
    let mut found = Vec::new();
    // A trailing slash is a folder git ignores whole. Links come without it.
    for entry in listed.split('\0').filter_map(|name| name.strip_suffix('/')) {
        let relative = Path::new(entry);
        let known = relative
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| BUILD_OUTPUT_DIRS.contains(&name));
        let path = worktree.join(relative);
        if !known || !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let literal = format!(":(literal){entry}");
        let tracked = cli
            .run(worktree, ["ls-files", "-z", "--", &literal])
            .await?;
        if tracked.stdout_bytes.is_empty() {
            found.push(path);
        }
    }
    Ok(found)
}

/// Removes the build folders and returns the bytes they took.
pub async fn remove_build_outputs(cli: &GitCli, worktree: &Path) -> Result<u64, GitError> {
    let folders = build_outputs(cli, worktree).await?;
    tokio::task::spawn_blocking(move || {
        let mut freed = 0;
        for folder in folders {
            let bytes = size_on_disk(&folder);
            std::fs::remove_dir_all(&folder)?;
            freed += bytes;
        }
        Ok::<u64, std::io::Error>(freed)
    })
    .await
    .map_err(|err| GitError::Parse(format!("cleanup task failed: {err}")))?
    .map_err(GitError::from)
}

/// Bytes the files under `root` take. Links are not followed and a file with
/// several names counts once. Blocking: call it outside async tasks.
pub fn size_on_disk(root: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;

    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![root.to_path_buf()];
    let mut total = 0;
    while let Some(path) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else if meta.nlink() > 1 && !seen.insert((meta.dev(), meta.ino())) {
            continue;
        }
        total += meta.blocks() * 512;
    }
    total
}

/// Why a worktree has to stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    UncommittedChanges,
    /// No merged pull request holds the commit of the worktree: it has commits
    /// that were not pushed, or its pull request is not merged.
    NotMerged,
}

/// Removes the worktree only when nothing in it is lost: no uncommitted change,
/// and a merged pull request of its branch holds its current commit. The branch
/// stays. `None` means it was removed.
pub async fn remove_merged_worktree(
    cli: &GitCli,
    gh: &GhCli,
    repo_path: &Path,
    worktree: &Path,
    branch: &str,
) -> Result<Option<KeepReason>, GitError> {
    if has_uncommitted_changes(cli, worktree).await? {
        return Ok(Some(KeepReason::UncommittedChanges));
    }
    let checked_out = cli
        .run(worktree, ["rev-parse", "--abbrev-ref", "HEAD"])
        .await?
        .stdout_lossy();
    let head = cli
        .run(worktree, ["rev-parse", "HEAD"])
        .await?
        .stdout_lossy();
    if checked_out.trim() != branch || !gh.is_head_merged(repo_path, branch, head.trim()).await? {
        return Ok(Some(KeepReason::NotMerged));
    }
    // Without --force, git refuses if something changed since the checks above.
    let path = worktree.to_string_lossy().into_owned();
    cli.run(repo_path, ["worktree", "remove", &path]).await?;
    Ok(None)
}

pub async fn has_uncommitted_changes(cli: &GitCli, worktree: &Path) -> Result<bool, GitError> {
    let status = cli
        .run(
            worktree,
            ["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    Ok(!status.stdout_bytes.is_empty())
}
