//! Per-workspace agent role settings wire types (`settings.*`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

/// Permission override accepted for editable workflow roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RolePermission {
    Read,
    Write,
}

/// Configured provider, optional model, and optional permission for one role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RoleSetting {
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<RolePermission>,
}

/// Params of `settings.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsGetParams {
    pub workspace_id: String,
}

/// Params of `settings.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdateParams {
    pub workspace_id: String,
    pub roles: BTreeMap<String, RoleSetting>,
}

/// Result of `settings.get` and `settings.update`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsResult {
    pub roles: BTreeMap<String, RoleSetting>,
}

/// Agents and heavy jobs that run at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueueLimitValues {
    pub agents: u32,
    pub heavy: u32,
}

/// Result of `settings.queue_limits.get` and `settings.queue_limits.set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueueLimitsResult {
    /// What the queue uses now.
    pub current: QueueLimitValues,
    /// What fits this machine.
    pub recommended: QueueLimitValues,
    /// The user changed the limits: they do not follow the recommendation.
    pub customized: bool,
    pub max: QueueLimitValues,
}

/// Params of `settings.queue_limits.set`. `reset` goes back to the recommended
/// values and ignores the others; a missing value keeps the current one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueueLimitsSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
}
