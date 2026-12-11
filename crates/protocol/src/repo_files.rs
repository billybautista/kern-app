//! Read-only file browsing of a worktree (`files.tree`, `files.read`).

use serde::{Deserialize, Serialize};
use specta::Type;

/// Params of `files.tree`. With `knownVersion` equal to the current one the
/// answer carries no paths (`unchanged`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilesTreeParams {
    pub workspace_id: String,
    pub repo_id: String,
    /// Worktree of this feature; without it, the repo checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_version: Option<String>,
}

/// Paths relative to the worktree, sorted. Files git ignores are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilesTreeResult {
    pub version: String,
    pub unchanged: bool,
    pub paths: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilesReadParams {
    pub workspace_id: String,
    pub repo_id: String,
    /// Worktree of this feature; without it, the repo checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    pub path: String,
}

/// Params of `repo.icon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoIconParams {
    pub workspace_id: String,
    pub repo_id: String,
}

/// The icon the repository ships, base64 in `content`. Both are absent when it
/// has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepoIconResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FileContentKindInfo {
    Text,
    Markdown,
    Image,
    Pdf,
    Unsupported,
}

/// `content` is text for `text` and `markdown`, base64 for `image` and `pdf`,
/// and empty for `unsupported`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilesReadResult {
    pub path: String,
    pub kind: FileContentKindInfo,
    pub size: u32,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}
