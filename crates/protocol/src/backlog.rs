//! The backlog of a session (`thread.backlog*` and `thread.waves`).

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::features::TaskSizeInfo;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BacklogZone {
    /// Name of a repository of the project.
    pub repo: String,
    /// Folders or files inside it. None means the whole repository.
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BacklogItem {
    /// Identifies the item inside its backlog; `dependsOn` refers to it.
    pub key: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub criteria: Vec<String>,
    pub zones: Vec<BacklogZone>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub size: TaskSizeInfo,
    /// For very large requests, the stage the task belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The task of the session that does this item, once it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Backlog {
    pub thread_id: String,
    pub version: u32,
    pub items: Vec<BacklogItem>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogResult {
    /// The latest version, if the session has a backlog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backlog: Option<Backlog>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogSaveParams {
    pub thread_id: String,
    pub items: Vec<BacklogItem>,
}

/// Computed from the latest backlog and the current state of its tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWavesResult {
    pub waves: Vec<Vec<String>>,
    pub critical_path: Vec<String>,
    /// Blocked items and everything that waits for them.
    pub held: Vec<String>,
}
