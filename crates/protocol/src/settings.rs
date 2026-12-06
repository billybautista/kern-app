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
