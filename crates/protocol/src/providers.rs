//! Passive agent provider status, capabilities and change notification payloads.
//!
//! Account details (email, user name, organization, plan, account id) and local
//! executable paths are deliberately omitted from the wire protocol.

use serde::{Deserialize, Serialize};
use specta::Type;

/// Authentication status reported for a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthState {
    Authenticated,
    Unauthenticated,
    Unknown,
}

/// Closed diagnostic note for a provider status check (no free-form CLI text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatusNoteInfo {
    BinaryNotFound,
    VersionCheckFailed,
    AuthCheckFailed,
    AuthCheckTimedOut,
}

/// Honest capabilities advertised by an agent provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilitiesInfo {
    pub live_session: bool,
    pub resume: bool,
    pub structured_output: bool,
    pub steer: bool,
    pub interrupt: bool,
    pub interactive_permissions: bool,
    pub token_usage: bool,
    pub cost: bool,
}

/// Model descriptor advertised by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    /// Effort levels the model takes, from less to more. Empty when unknown.
    pub efforts: Vec<String>,
}

/// Passive status snapshot for one agent provider.
///
/// Never includes account identity (email, name, organization, plan, account id),
/// raw CLI output, or local binary paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    /// Normalized version token (e.g. `1.2.3`), never arbitrary CLI text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub authenticated: ProviderAuthState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_note: Option<ProviderStatusNoteInfo>,
    pub capabilities: ProviderCapabilitiesInfo,
    pub models: Vec<ProviderModelInfo>,
    /// RFC 3339, UTC.
    pub checked_at: String,
}

/// Result of `providers.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersListResult {
    pub providers: Vec<ProviderInfo>,
    pub cached: bool,
    /// RFC 3339, UTC.
    pub checked_at: String,
    /// RFC 3339, UTC.
    pub expires_at: String,
}

/// Result of `providers.refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersRefreshResult {
    pub providers: Vec<ProviderInfo>,
    pub changed: bool,
    /// RFC 3339, UTC.
    pub checked_at: String,
    /// RFC 3339, UTC.
    pub expires_at: String,
}

/// Params of `providers.changed` (topic `system`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersChangedParams {
    pub providers: Vec<ProviderInfo>,
    /// RFC 3339, UTC.
    pub checked_at: String,
}
