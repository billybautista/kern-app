//! Agent provider contract, process supervisor, stdio transports, fake replay
//! provider and Cursor adapter.

pub mod contract;
pub mod cursor;
pub mod error;
pub mod events;
pub mod fake;
pub mod schema;
pub mod supervisor;
pub mod transport;

pub use contract::{
    AgentProvider, AgentRequestDecision, AgentRequestResponse, AuthState, BoxFuture,
    DEFAULT_TURN_TIMEOUT, PermissionMode, ProviderCapabilities, ProviderStatus, SessionHandle,
    SessionId, SessionRequest, TurnInput, TurnStream,
};
pub use cursor::{
    CURSOR_CONFIG_DIR_ENV, CursorProvider, CursorTurnLaunchPlan, DEFAULT_CURSOR_BINARY,
    build_cursor_turn_plan, classify_cursor_error,
};
pub use error::{AgentError, ErrorClass};
pub use events::{
    AgentEvent, AgentRequestKind, FileChangeKind, MessageRole, RedactedEventSender,
    redact_agent_event,
};
pub use fake::{FakeProvider, RecordingSource};
pub use schema::{extract_and_validate, extract_json_value, validate_json_schema};
pub use supervisor::{
    CancelHandle, DEFAULT_CANCEL_GRACE, ProcessOutput, ProcessRegistry, ProcessSupervisor,
    SpawnSpec, StdioConfig, SupervisedChild,
};
pub use transport::{
    DEFAULT_MAX_LINE_BYTES, IncomingNotification, IncomingRequest, IncomingRequestResponder,
    JsonRpcChannels, JsonRpcId, StdioJsonRpc, StdioJsonl, StdioJsonlReader, StdioJsonlWriter,
};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::AgentProvider;

    #[test]
    fn agent_provider_trait_is_dyn_compatible() {
        fn _assert_dyn(_: Arc<dyn AgentProvider>) {}
    }
}
