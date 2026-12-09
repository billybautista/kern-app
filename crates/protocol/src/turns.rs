//! Clocks of a running provider turn.

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TurnLiveState {
    Running,
    Idle,
    Finished,
}

/// Params of `turn.activity`, on `chat:<id>` or `feature:<id>`. Never persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TurnActivityParams {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    /// RFC 3339, UTC.
    pub started_at: String,
    /// RFC 3339, UTC.
    pub last_event_at: String,
    #[specta(type = Number)]
    pub elapsed_seconds: u64,
    #[specta(type = Number)]
    pub idle_seconds: u64,
    pub state: TurnLiveState,
}

/// Params of `turn.idle`: sent once per period of silence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TurnIdleParams {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    /// RFC 3339, UTC.
    pub started_at: String,
    /// RFC 3339, UTC.
    pub last_event_at: String,
    #[specta(type = Number)]
    pub elapsed_seconds: u64,
    #[specta(type = Number)]
    pub idle_seconds: u64,
}
