//! Server notifications.

use serde::{Deserialize, Serialize};
use specta::Type;

pub const SYSTEM_LOG: &str = "system.log";

/// Every notification method name.
pub const ALL: [&str; 1] = [SYSTEM_LOG];

/// A server notification: its wire name and its params type.
pub trait NotificationSpec {
    const NAME: &'static str;
    type Params: Type;
}

pub struct SystemLog;

impl NotificationSpec for SystemLog {
    const NAME: &'static str = SYSTEM_LOG;
    type Params = SystemLogParams;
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

/// Params of `system.log` (topic `system`). Defined and typed, not emitted yet.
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "method", content = "params")]
pub enum ServerNotification {
    #[serde(rename = "system.log")]
    SystemLog(SystemLogParams),
}

impl ServerNotification {
    /// The wire envelope (`{"jsonrpc":"2.0","method":..,"params":..}`).
    pub fn into_envelope(
        self,
    ) -> Result<crate::envelope::Notification<serde_json::Value>, serde_json::Error> {
        let (method, params) = match self {
            ServerNotification::SystemLog(params) => (SYSTEM_LOG, serde_json::to_value(params)?),
        };
        Ok(crate::envelope::Notification {
            jsonrpc: crate::envelope::JsonRpcVersion::V2,
            method: method.to_owned(),
            params,
        })
    }
}
