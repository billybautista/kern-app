//! Server notifications.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::chat::{ChatEventParams, ChatUpdatedParams};
use crate::features::{FeatureEventParams, FeatureUpdatedParams};
use crate::providers::ProvidersChangedParams;
use crate::system::{SystemActivityChangedParams, SystemFeatureFinishedParams};
use crate::tasks::{TaskCreatedParams, TaskResolvedParams};
use crate::turns::{TurnActivityParams, TurnIdleParams};

pub const SYSTEM_LOG: &str = "system.log";
pub const TASK_CREATED: &str = "task.created";
pub const TASK_RESOLVED: &str = "task.resolved";
pub const PROVIDERS_CHANGED: &str = "providers.changed";
pub const CHAT_EVENT: &str = "chat.event";
pub const CHAT_UPDATED: &str = "chat.updated";
pub const FEATURE_EVENT: &str = "feature.event";
pub const FEATURE_UPDATED: &str = "feature.updated";
pub const SYSTEM_ACTIVITY_CHANGED: &str = "system.activity_changed";
pub const SYSTEM_FEATURE_FINISHED: &str = "system.feature_finished";

pub const TURN_ACTIVITY: &str = "turn.activity";
pub const TURN_IDLE: &str = "turn.idle";

/// Every notification method name.
pub const ALL: [&str; 12] = [
    SYSTEM_LOG,
    TASK_CREATED,
    TASK_RESOLVED,
    PROVIDERS_CHANGED,
    CHAT_EVENT,
    CHAT_UPDATED,
    FEATURE_EVENT,
    FEATURE_UPDATED,
    SYSTEM_ACTIVITY_CHANGED,
    SYSTEM_FEATURE_FINISHED,
    TURN_ACTIVITY,
    TURN_IDLE,
];

/// A server notification: its wire name and its params type.
pub trait NotificationSpec {
    const NAME: &'static str;
    type Params: Type;
}

pub struct SystemLog;
pub struct TaskCreated;
pub struct TaskResolved;
pub struct ProvidersChanged;
pub struct ChatEvent;
pub struct ChatUpdated;
pub struct FeatureEvent;
pub struct FeatureUpdated;
pub struct SystemActivityChanged;
pub struct FeatureFinished;
pub struct TurnActivity;
pub struct TurnIdle;

impl NotificationSpec for TurnActivity {
    const NAME: &'static str = TURN_ACTIVITY;
    type Params = TurnActivityParams;
}

impl NotificationSpec for TurnIdle {
    const NAME: &'static str = TURN_IDLE;
    type Params = TurnIdleParams;
}

impl NotificationSpec for SystemLog {
    const NAME: &'static str = SYSTEM_LOG;
    type Params = SystemLogParams;
}

impl NotificationSpec for TaskCreated {
    const NAME: &'static str = TASK_CREATED;
    type Params = TaskCreatedParams;
}

impl NotificationSpec for TaskResolved {
    const NAME: &'static str = TASK_RESOLVED;
    type Params = TaskResolvedParams;
}

impl NotificationSpec for ProvidersChanged {
    const NAME: &'static str = PROVIDERS_CHANGED;
    type Params = ProvidersChangedParams;
}

impl NotificationSpec for ChatEvent {
    const NAME: &'static str = CHAT_EVENT;
    type Params = ChatEventParams;
}

impl NotificationSpec for ChatUpdated {
    const NAME: &'static str = CHAT_UPDATED;
    type Params = ChatUpdatedParams;
}

impl NotificationSpec for FeatureEvent {
    const NAME: &'static str = FEATURE_EVENT;
    type Params = FeatureEventParams;
}

impl NotificationSpec for FeatureUpdated {
    const NAME: &'static str = FEATURE_UPDATED;
    type Params = FeatureUpdatedParams;
}

impl NotificationSpec for SystemActivityChanged {
    const NAME: &'static str = SYSTEM_ACTIVITY_CHANGED;
    type Params = SystemActivityChangedParams;
}

impl NotificationSpec for FeatureFinished {
    const NAME: &'static str = SYSTEM_FEATURE_FINISHED;
    type Params = SystemFeatureFinishedParams;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Params of `system.log` (topic `system`). Messages are redacted before emission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemLogParams {
    pub level: LogLevel,
    pub message: String,
    pub target: String,
    /// RFC 3339, UTC.
    pub timestamp: String,
}

/// Every server notification as one tagged union.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "method", content = "params")]
pub enum ServerNotification {
    #[serde(rename = "system.log")]
    SystemLog(SystemLogParams),
    #[serde(rename = "task.created")]
    TaskCreated(TaskCreatedParams),
    #[serde(rename = "task.resolved")]
    TaskResolved(TaskResolvedParams),
    #[serde(rename = "providers.changed")]
    ProvidersChanged(ProvidersChangedParams),
    #[serde(rename = "chat.event")]
    ChatEvent(ChatEventParams),
    #[serde(rename = "chat.updated")]
    ChatUpdated(ChatUpdatedParams),
    #[serde(rename = "feature.event")]
    FeatureEvent(FeatureEventParams),
    #[serde(rename = "feature.updated")]
    FeatureUpdated(FeatureUpdatedParams),
    #[serde(rename = "system.activity_changed")]
    ActivityChanged(SystemActivityChangedParams),
    #[serde(rename = "system.feature_finished")]
    FeatureFinished(SystemFeatureFinishedParams),
    #[serde(rename = "turn.activity")]
    TurnActivity(TurnActivityParams),
    #[serde(rename = "turn.idle")]
    TurnIdle(TurnIdleParams),
}

impl ServerNotification {
    /// The wire envelope (`{"jsonrpc":"2.0","method":..,"params":..}`).
    pub fn into_envelope(
        self,
    ) -> Result<crate::envelope::Notification<serde_json::Value>, serde_json::Error> {
        let (method, params) = match self {
            ServerNotification::SystemLog(params) => (SYSTEM_LOG, serde_json::to_value(params)?),
            ServerNotification::TaskCreated(params) => {
                (TASK_CREATED, serde_json::to_value(params)?)
            }
            ServerNotification::TaskResolved(params) => {
                (TASK_RESOLVED, serde_json::to_value(params)?)
            }
            ServerNotification::ProvidersChanged(params) => {
                (PROVIDERS_CHANGED, serde_json::to_value(params)?)
            }
            ServerNotification::ChatEvent(params) => (CHAT_EVENT, serde_json::to_value(params)?),
            ServerNotification::ChatUpdated(params) => {
                (CHAT_UPDATED, serde_json::to_value(params)?)
            }
            ServerNotification::FeatureEvent(params) => {
                (FEATURE_EVENT, serde_json::to_value(params)?)
            }
            ServerNotification::FeatureUpdated(params) => {
                (FEATURE_UPDATED, serde_json::to_value(params)?)
            }
            ServerNotification::ActivityChanged(params) => {
                (SYSTEM_ACTIVITY_CHANGED, serde_json::to_value(params)?)
            }
            ServerNotification::FeatureFinished(params) => {
                (SYSTEM_FEATURE_FINISHED, serde_json::to_value(params)?)
            }
            ServerNotification::TurnActivity(params) => {
                (TURN_ACTIVITY, serde_json::to_value(params)?)
            }
            ServerNotification::TurnIdle(params) => (TURN_IDLE, serde_json::to_value(params)?),
        };
        Ok(crate::envelope::Notification {
            jsonrpc: crate::envelope::JsonRpcVersion::V2,
            method: method.to_owned(),
            params,
        })
    }
}
