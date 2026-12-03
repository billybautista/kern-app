//! Server notifications.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::providers::ProvidersChangedParams;
use crate::tasks::{TaskCreatedParams, TaskResolvedParams};

pub const SYSTEM_LOG: &str = "system.log";
pub const TASK_CREATED: &str = "task.created";
pub const TASK_RESOLVED: &str = "task.resolved";
pub const PROVIDERS_CHANGED: &str = "providers.changed";

/// Every notification method name.
pub const ALL: [&str; 4] = [SYSTEM_LOG, TASK_CREATED, TASK_RESOLVED, PROVIDERS_CHANGED];

/// A server notification: its wire name and its params type.
pub trait NotificationSpec {
    const NAME: &'static str;
    type Params: Type;
}

pub struct SystemLog;
pub struct TaskCreated;
pub struct TaskResolved;
pub struct ProvidersChanged;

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
        };
        Ok(crate::envelope::Notification {
            jsonrpc: crate::envelope::JsonRpcVersion::V2,
            method: method.to_owned(),
            params,
        })
    }
}
