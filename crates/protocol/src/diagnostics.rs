//! Diagnostics wire types (`diagnostics.*`).
//!
//! The report carries counts and facts about the installation only: never
//! titles, descriptions, prompts, code or the paths of the user's repositories.

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;

use crate::providers::{ProviderAuthState, ProviderStatusNoteInfo};
use crate::tasks::FeatureStatus;

/// Params of `diagnostics.get` and `diagnostics.export`. They also accept
/// `null`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsParams {
    /// Version of the calling app, echoed in the report: kernd cannot know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
}

/// Status of one provider as the last `providers.list` check left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsProvider {
    pub id: String,
    pub name: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub authenticated: ProviderAuthState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_note: Option<ProviderStatusNoteInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsFeatureCount {
    pub status: FeatureStatus,
    pub count: u32,
}

/// Result of `diagnostics.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub kernd_version: String,
    pub protocol_version: u32,
    pub schema_version: u32,
    pub os: String,
    pub arch: String,
    pub data_dir: String,
    pub logs_dir: String,
    pub worktrees_dir: String,
    pub providers: Vec<DiagnosticsProvider>,
    /// RFC 3339, UTC. Absent when no provider check has run yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers_checked_at: Option<String>,
    pub feature_counts: Vec<DiagnosticsFeatureCount>,
}

/// Result of `diagnostics.export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExportResult {
    /// Absolute path of the exported file, inside `<dataDir>/diagnostics`.
    pub path: String,
    #[specta(type = Number)]
    pub bytes: u64,
}
