//! Cloning a repository into a project and moving its checkout between branches
//! (`repo.clone`, `repo.branches`, `repo.switch_branch`).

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
