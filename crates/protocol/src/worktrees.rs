//! The worktrees of a workspace: what each one takes and their cleanup.

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;

use crate::features::WorktreeStateInfo;
use crate::tasks::FeatureStatus;

/// Params of `worktrees.list` and `worktrees.cleanup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeUsageInfo {
    pub feature_id: String,
    pub readable_id: String,
    pub title: String,
    pub status: FeatureStatus,
    pub repo_id: String,
    pub repo_name: String,
    pub path: String,
    pub branch: String,
    pub state: WorktreeStateInfo,
    /// Bytes the folder takes on disk.
    #[specta(type = Number)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesResult {
    /// Worktrees still on disk, biggest first.
    pub worktrees: Vec<WorktreeUsageInfo>,
    #[specta(type = Number)]
    pub total_bytes: u64,
    /// Worktrees removed by this call. Always zero for `worktrees.list`.
    pub removed: u32,
}
