//! Global system activity summary and terminal-transition notification wire types.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::features::FeatureSummary;
use crate::tasks::FeatureStatus;

/// Deduplicated feature entry in `system.activity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityFeatureSummary {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub readable_id: String,
    pub title: String,
    pub status: FeatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step: Option<String>,
    pub pending_tasks: u32,
    pub updated_at: String,
}

/// Result of `system.activity`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemActivityResult {
    pub running_features: Vec<ActivityFeatureSummary>,
    pub pending_features: Vec<ActivityFeatureSummary>,
}

/// Params of `system.activity_changed` (published on `system`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemActivityChangedParams {}

/// Params of `system.feature_finished` (published on `system` when a feature
/// transitions into `completed`, `failed`, or `cancelled`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemFeatureFinishedParams {
    pub feature: FeatureSummary,
    pub event_id: String,
}
