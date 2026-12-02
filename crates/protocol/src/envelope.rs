//! JSON-RPC 2.0 envelopes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use specta_typescript::{Number, Unknown};

use crate::error::RpcError;

/// The `"jsonrpc"` member. Serializes as exactly `"2.0"` and rejects any other
/// value when deserializing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum JsonRpcVersion {
    #[serde(rename = "2.0")]
    V2,
}

/// Request id: an integer or a string. Floats (even `1.0`), booleans, objects
/// and arrays are not valid ids. `0` and `""` are valid.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(untagged)]
pub enum RequestId {
    Number(#[specta(type = Number)] i64),
    String(String),
}

/// A client request (or, without `id` on the wire, a notification).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub jsonrpc: JsonRpcVersion,
    pub id: RequestId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Unknown)]
    pub params: Option<Value>,
}

/// Successful response. Never carries `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SuccessResponse<T> {
    pub jsonrpc: JsonRpcVersion,
    pub id: RequestId,
    pub result: T,
}

impl<T> SuccessResponse<T> {
    pub fn new(id: RequestId, result: T) -> Self {
        Self {
            jsonrpc: JsonRpcVersion::V2,
            id,
            result,
        }
    }
}

/// Error response. Never carries `result`. `id` is `null` when the request id
/// could not be determined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub jsonrpc: JsonRpcVersion,
    pub id: Option<RequestId>,
    pub error: RpcError,
}

impl ErrorResponse {
    pub fn new(id: Option<RequestId>, error: RpcError) -> Self {
        Self {
            jsonrpc: JsonRpcVersion::V2,
            id,
            error,
        }
    }

    /// Response for a binary WebSocket frame: only text JSON is supported.
    pub fn parse_error_binary() -> Self {
        Self::new(
            None,
            RpcError::parse_error("only text JSON frames are supported"),
        )
    }
}

/// Server notification: like a request, without `id`, and never answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Notification<P> {
    pub jsonrpc: JsonRpcVersion,
    pub method: String,
    pub params: P,
}
