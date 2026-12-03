//! The common error type and its codes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use specta_typescript::Unknown;

use crate::PROTOCOL_VERSION;
use crate::methods::ProtocolVersionMismatchData;

/// Error codes: the JSON-RPC 2.0 standard ones plus Kern's own in the
/// server-defined range -32000..-32099.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ErrorCode {
    /// Invalid JSON, or a binary frame.
    ParseError = -32700,
    /// Not a valid request object (bad structure, missing `jsonrpc`, batch).
    InvalidRequest = -32600,
    MethodNotFound = -32601,
    InvalidParams = -32602,
    InternalError = -32603,
    /// A request other than `handshake` arrived before a successful handshake.
    HandshakeRequired = -32000,
    /// The client's protocol version differs from the server's.
    ProtocolVersionMismatch = -32001,
    /// `handshake` was sent again after a successful one.
    HandshakeAlreadyCompleted = -32002,
    /// The requested workspace, repository, or entity does not exist.
    NotFound = -32003,
    /// A conflicting entity already exists (e.g. duplicate repo path or name).
    AlreadyExists = -32004,
    /// A filesystem path parameter is missing, invalid, or not a directory.
    InvalidPath = -32005,
    /// The target entity is in a state that rejects the requested operation.
    InvalidState = -32006,
    /// A chat already has a turn running (use `chat.steer` instead of `chat.send`).
    ChatBusy = -32007,
    /// A workflow YAML definition failed syntax, schema, or guarantee validation.
    WorkflowInvalid = -32008,
    /// A feature is not ready for the requested lifecycle transition (e.g. missing approved brief or workflow).
    FeatureNotReady = -32009,
    /// A brief approval targeted a version older than the latest version.
    BriefVersionStale = -32010,
}

impl ErrorCode {
    /// Every code, in a fixed order (used by the TypeScript generator).
    pub const ALL: [ErrorCode; 16] = [
        ErrorCode::ParseError,
        ErrorCode::InvalidRequest,
        ErrorCode::MethodNotFound,
        ErrorCode::InvalidParams,
        ErrorCode::InternalError,
        ErrorCode::HandshakeRequired,
        ErrorCode::ProtocolVersionMismatch,
        ErrorCode::HandshakeAlreadyCompleted,
        ErrorCode::NotFound,
        ErrorCode::AlreadyExists,
        ErrorCode::InvalidPath,
        ErrorCode::InvalidState,
        ErrorCode::ChatBusy,
        ErrorCode::WorkflowInvalid,
        ErrorCode::FeatureNotReady,
        ErrorCode::BriefVersionStale,
    ];

    pub const fn code(self) -> i32 {
        self as i32
    }

    /// PascalCase name, used as the key in the generated TypeScript constant.
    pub const fn name(self) -> &'static str {
        match self {
            ErrorCode::ParseError => "ParseError",
            ErrorCode::InvalidRequest => "InvalidRequest",
            ErrorCode::MethodNotFound => "MethodNotFound",
            ErrorCode::InvalidParams => "InvalidParams",
            ErrorCode::InternalError => "InternalError",
            ErrorCode::HandshakeRequired => "HandshakeRequired",
            ErrorCode::ProtocolVersionMismatch => "ProtocolVersionMismatch",
            ErrorCode::HandshakeAlreadyCompleted => "HandshakeAlreadyCompleted",
            ErrorCode::NotFound => "NotFound",
            ErrorCode::AlreadyExists => "AlreadyExists",
            ErrorCode::InvalidPath => "InvalidPath",
            ErrorCode::InvalidState => "InvalidState",
            ErrorCode::ChatBusy => "ChatBusy",
            ErrorCode::WorkflowInvalid => "WorkflowInvalid",
            ErrorCode::FeatureNotReady => "FeatureNotReady",
            ErrorCode::BriefVersionStale => "BriefVersionStale",
        }
    }

    pub fn from_code(code: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.code() == code)
    }
}

/// The common error: an integer code, a human-readable English message and
/// optional structured data. Messages never contain the auth token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message} (code {code})")]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Unknown)]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code: code.code(),
            message: message.into(),
            data: None,
        }
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ParseError, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            ErrorCode::MethodNotFound,
            format!("unknown method: {method}"),
        )
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidParams, message)
    }

    pub fn internal_error(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InternalError, message)
    }

    pub fn handshake_required() -> Self {
        Self::new(
            ErrorCode::HandshakeRequired,
            "handshake required before any other request",
        )
    }

    pub fn handshake_already_completed() -> Self {
        Self::new(
            ErrorCode::HandshakeAlreadyCompleted,
            "handshake already completed on this connection",
        )
    }

    pub fn protocol_version_mismatch(received_version: u32) -> Self {
        let data = ProtocolVersionMismatchData {
            supported_version: PROTOCOL_VERSION,
            received_version,
        };
        let error = Self::new(
            ErrorCode::ProtocolVersionMismatch,
            format!("incompatible protocol version: server supports {PROTOCOL_VERSION}"),
        );
        match serde_json::to_value(data) {
            Ok(value) => error.with_data(value),
            Err(_) => error,
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn already_exists(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::AlreadyExists, message)
    }

    pub fn invalid_path(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidPath, message)
    }

    pub fn invalid_state(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidState, message)
    }

    pub fn chat_busy(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ChatBusy, message)
    }

    pub fn workflow_invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::WorkflowInvalid, message)
    }

    pub fn feature_not_ready(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::FeatureNotReady, message)
    }

    pub fn brief_version_stale(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BriefVersionStale, message)
    }
}
