//! Cloning a repository into a project, moving its checkout between branches
//! and the work in it that is not on `origin` yet (`repo.clone`,
//! `repo.branches`, `repo.switch_branch`, `thread.local_work`,
//! `repo.publish_local_work`).

use serde::{Deserialize, Serialize};
use specta::Type;

/// Clones the repository into `parentDir/name` and adds it like `repo.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoCloneParams {
    pub workspace_id: String,
    /// The project that gets the repository. General without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// `owner/repo` for GitHub, an `https://` or `ssh://` URL, or `git@host:path`.
    pub url: String,
    /// An existing folder that will hold the clone.
    pub parent_dir: String,
    /// Folder of the clone. The name of the repository without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchesParams {
    pub repo_id: String,
}

/// Switching never discards work: with uncommitted changes it is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoSwitchBranchParams {
    pub repo_id: String,
    pub branch: String,
    /// Creates the branch from the current one.
    pub create: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchesResult {
    /// Absent on a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub branches: Vec<String>,
    /// The checkout has changes that are not committed.
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLocalWorkParams {
    pub thread_id: String,
}

/// A repository whose checkout has work that the worktrees of the tasks,
/// which start from `baseBranch` on `origin`, would not get.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoLocalWork {
    pub repo_id: String,
    pub repo: String,
    /// Absent on a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub base_branch: String,
    /// Commits in the checkout that `baseBranch` on `origin` does not have.
    pub commits_missing: u32,
    /// Staged, unstaged, untracked and conflicted files.
    pub uncommitted_files: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLocalWorkResult {
    /// Only the repositories with such work; empty when the tasks can start.
    pub repos: Vec<RepoLocalWork>,
}

/// Commits everything in the checkout and pushes it to its base branch. Only
/// when the checkout is on that branch; secret files stay out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoPublishLocalWorkParams {
    pub repo_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoPublishLocalWorkResult {
    pub branch: String,
    /// The new commit; absent when there was nothing to commit, only to push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Secret files that were left out.
    pub skipped: Vec<String>,
}
