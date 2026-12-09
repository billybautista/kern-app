//! Typed errors and normalized error classes for agent providers and transports.

use std::path::PathBuf;
use std::time::Duration;

use kern_core::Redactor;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Normalized failure classification emitted in [`crate::AgentEvent::TurnFailed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    /// Temporary network/service error that may succeed on retry.
    Transient,
    /// Authentication or login failure.
    Auth,
    /// Provider rate limit or quota exhaustion (often paired with `reset_at`).
    RateLimit,
    /// Local environment issue (missing binary, permissions, config error).
    Environment,
    /// Agent-level failure (invalid structured output, unrecoverable tool/model error).
    Agent,
    /// Fatal unrecoverable error.
    Fatal,
}

/// Errors returned by [`crate::AgentProvider`], the process supervisor, and transports.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("provider '{provider}' does not support capability '{capability}'")]
    UnsupportedCapability {
        provider: String,
        capability: &'static str,
    },

    #[error("session not found: {0}")]
    SessionNotFound(String),

    #[error("a turn is already active on session {0}")]
    TurnAlreadyActive(String),

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("invalid recording at line {line}: {message}")]
    InvalidRecording {
        path: Option<PathBuf>,
        line: usize,
        message: String,
    },

    #[error("failed to spawn process '{program}': {source}")]
    ProcessSpawn {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("process failed: {message}")]
    ProcessFailed {
        message: String,
        exit_code: Option<i32>,
    },

    #[error("operation timed out after {0:?}")]
    Timeout(Duration),

    #[error("operation cancelled")]
    Cancelled,

    #[error("line length {actual} exceeds maximum limit of {limit} bytes")]
    LineTooLong { limit: usize, actual: usize },

    #[error("transport closed: {0}")]
    TransportClosed(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("json-rpc error {code}: {message}")]
    JsonRpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },

    #[error("structured output failed schema validation: {}", .0.join("; "))]
    SchemaValidation(Vec<String>),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl AgentError {
    /// Maps an [`AgentError`] to a normalized [`ErrorClass`].
    pub fn error_class(&self) -> ErrorClass {
        match self {
            Self::Timeout(_) => ErrorClass::Transient,
            Self::Cancelled => ErrorClass::Fatal,
            Self::ProcessSpawn { .. }
            | Self::InvalidRequest(_)
            | Self::InvalidRecording { .. }
            | Self::UnsupportedCapability { .. }
            | Self::SessionNotFound(_)
            | Self::TurnAlreadyActive(_) => ErrorClass::Environment,
            Self::SchemaValidation(_) => ErrorClass::Agent,
            Self::LineTooLong { .. }
            | Self::TransportClosed(_)
            | Self::Protocol(_)
            | Self::JsonRpc { .. }
            | Self::ProcessFailed { .. }
            | Self::Io(_)
            | Self::Json(_) => ErrorClass::Agent,
        }
    }

    /// Returns a copy of this error with any secret strings redacted.
    pub fn redact(self, redactor: &Redactor) -> Self {
        match self {
            Self::InvalidRequest(msg) => Self::InvalidRequest(redactor.redact(&msg)),
            Self::InvalidRecording {
                path,
                line,
                message,
            } => Self::InvalidRecording {
                path,
                line,
                message: redactor.redact(&message),
            },
            Self::ProcessFailed { message, exit_code } => Self::ProcessFailed {
                message: redactor.redact(&message),
                exit_code,
            },
            Self::TransportClosed(msg) => Self::TransportClosed(redactor.redact(&msg)),
            Self::Protocol(msg) => Self::Protocol(redactor.redact(&msg)),
            Self::JsonRpc {
                code,
                message,
                data,
            } => Self::JsonRpc {
                code,
                message: redactor.redact(&message),
                data: data.map(|v| redactor.redact_json(&v)),
            },
            Self::SchemaValidation(errs) => {
                Self::SchemaValidation(errs.into_iter().map(|e| redactor.redact(&e)).collect())
            }
            Self::Io(err) => Self::Io(std::io::Error::new(
                err.kind(),
                redactor.redact(&err.to_string()),
            )),
            Self::Json(err) => Self::Protocol(redactor.redact(&err.to_string())),
            other => other,
        }
    }
}
