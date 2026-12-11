//! Settings wire types (`settings.*`).

use serde::{Deserialize, Serialize};
use specta::Type;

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
