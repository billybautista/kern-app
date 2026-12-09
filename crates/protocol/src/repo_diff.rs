//! Diff of a feature worktree (`git.diff`).

use serde::{Deserialize, Serialize};
use specta::Type;

/// What the diff is measured against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiffSource {
    /// Everything the feature changed, against the commit it started from.
    Feature,
    /// Files edited since the latest step started.
    LastStep,
    /// Changes not committed yet.
    Uncommitted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

/// Params of `git.diff`. With `knownVersion` equal to the current one the
/// answer carries no files (`unchanged`), so the app can ask often.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffParams {
    pub workspace_id: String,
    /// Without a feature (a chat session writes in the checkout) only the
    /// uncommitted changes of the repo checkout can be shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    pub repo_id: String,
    pub source: DiffSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_version: Option<String>,
}

/// One changed file with both sides. A binary or very large file comes with
/// empty sides and its flag set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileInfo {
    pub path: String,
    pub status: DiffFileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub truncated: bool,
    pub original: String,
    pub modified: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffResult {
    pub source: DiffSource,
    /// Changes whenever the worktree content or the source changes.
    pub version: String,
    pub unchanged: bool,
    pub files: Vec<DiffFileInfo>,
}
