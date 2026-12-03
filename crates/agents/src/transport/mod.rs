//! Bounded stdio transports (`StdioJsonl` and `StdioJsonRpc`).

pub mod stdio_jsonl;
pub mod stdio_jsonrpc;

pub use stdio_jsonl::{DEFAULT_MAX_LINE_BYTES, StdioJsonl, StdioJsonlReader, StdioJsonlWriter};
pub use stdio_jsonrpc::{
    IncomingNotification, IncomingRequest, IncomingRequestResponder, JsonRpcChannels, JsonRpcId,
    StdioJsonRpc,
};
